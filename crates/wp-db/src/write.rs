//! Inserts, updates, trash, and deletes for posts and pages.
//!
//! One call is one transaction. Table names come from the validated prefix.
//! Caller values are bound parameters. Slug, date, and revision rules live in
//! `wp-core`; this module only reads and writes rows.

use crate::Db;
use crate::error::Error;
use sqlx::Row;
use std::collections::BTreeSet;
use wp_core::php::{PhpKey, PhpValue, maybe_serialize};
use wp_core::post::{
    adjust_publish_status, date_floats, default_discussion_status, page_permalink, post_permalink,
    revision_fields_changed, site_local_to_gmt, sticky_ids, trashed_post_name, unique_post_slug,
};
use wp_core::term::sanitize_title;

const ZERO_DATE: &str = "0000-00-00 00:00:00";

/// Failure of a post write. Featured media and empty content are checked
/// before the transaction commits.
#[derive(Debug)]
pub enum WriteError {
    Database(Error),
    InvalidFeaturedMedia,
    EmptyContent,
    NotFound,
    AlreadyTrashed,
}

impl From<Error> for WriteError {
    fn from(err: Error) -> Self {
        Self::Database(err)
    }
}

impl From<sqlx::Error> for WriteError {
    fn from(err: sqlx::Error) -> Self {
        Self::Database(err.into())
    }
}

/// Fields a REST create or update may set. `None` leaves the stored value,
/// except on create, where `None` means the WordPress default.
#[derive(Debug, Clone)]
pub struct PostInput {
    pub user_id: i64,
    pub post_type: String,
    pub hierarchical: bool,
    pub title: Option<String>,
    pub content: Option<String>,
    pub excerpt: Option<String>,
    pub status: Option<String>,
    /// `Some` when the request included `slug`, including an empty string.
    pub slug: Option<String>,
    pub date_local: Option<String>,
    pub date_gmt: Option<String>,
    /// JSON `null` for `date` or `date_gmt`. WordPress clears both columns.
    pub reset_date: bool,
    /// Seconds east of UTC. `get_gmt_from_date` uses this when a GMT column is filled in.
    pub site_offset_seconds: i32,
    pub password: Option<String>,
    pub parent: Option<i64>,
    pub menu_order: Option<i64>,
    pub comment_status: Option<String>,
    pub ping_status: Option<String>,
    pub categories: Option<Vec<i64>>,
    pub tags: Option<Vec<i64>>,
    pub featured_media: Option<i64>,
    /// `Some` sticks or unsticks. `None` leaves the option alone.
    pub sticky: Option<bool>,
    pub now_local: String,
    pub now_gmt: String,
    pub now_unix: i64,
    pub permalink_structure: String,
    pub home: String,
    pub default_category: i64,
    pub default_comment_status: String,
    pub default_ping_status: String,
}

struct StoredPost {
    id: i64,
    author: i64,
    date: String,
    date_gmt: String,
    content: String,
    content_filtered: String,
    title: String,
    excerpt: String,
    status: String,
    post_type: String,
    comment_status: String,
    ping_status: String,
    password: String,
    slug: String,
    to_ping: String,
    pinged: String,
    parent: i64,
    menu_order: i64,
    mime_type: String,
    guid: String,
}

struct RowWrite {
    author: i64,
    date: String,
    date_gmt: String,
    content: String,
    content_filtered: String,
    title: String,
    excerpt: String,
    status: String,
    post_type: String,
    comment_status: String,
    ping_status: String,
    password: String,
    slug: String,
    to_ping: String,
    pinged: String,
    modified: String,
    modified_gmt: String,
    parent: i64,
    menu_order: i64,
    mime_type: String,
    guid: String,
}

struct SlugChoice<'a> {
    raw: &'a str,
    provided: bool,
    title: &'a str,
    status: &'a str,
    post_type: &'a str,
    hierarchical: bool,
    post_id: i64,
    parent: i64,
    structure: &'a str,
    current: Option<&'a str>,
    derive_from_title: bool,
    /// Stored `_wp_desired_post_slug`, restored while leaving trash.
    restored: bool,
}

type Tx<'c> = sqlx::Transaction<'c, sqlx::MySql>;

impl Db {
    /// `wp_insert_post` for a new post or page, including terms, counts, and meta.
    pub async fn create_post(&self, input: &PostInput) -> Result<i64, WriteError> {
        let mut tx = self.pool.begin().await?;
        let saved = loosen(&mut tx).await?;
        let result = async {
            reject_missing_media(&mut tx, self, input.featured_media).await?;
            let row = build_insert(self, &mut tx, input).await?;
            reject_empty(&row)?;
            let id = insert_row(self, &mut tx, &row).await?;
            let slug = finish_empty_slug(self, &mut tx, id, &row, input).await?;
            let guid = guid_for(self, &mut tx, id, &row, &slug, input).await?;
            update_guid(self, &mut tx, id, &guid).await?;
            note_publish(self, &mut tx, id, &row.post_type, &row.status, None).await?;
            apply_terms(self, &mut tx, id, &row.post_type, &row.status, input, None).await?;
            if let Some(media) = input.featured_media {
                set_thumbnail(self, &mut tx, id, media).await?;
            }
            if let Some(sticky) = input.sticky {
                set_sticky(self, &mut tx, id, sticky).await?;
            }
            Ok(id)
        }
        .await;
        close_write(tx, &saved, result).await
    }

    /// `wp_update_post` plus the REST term, media, sticky, and revision steps.
    pub async fn update_post(&self, id: i64, input: &PostInput) -> Result<(), WriteError> {
        let mut tx = self.pool.begin().await?;
        let saved = loosen(&mut tx).await?;
        let result = async {
            reject_missing_media(&mut tx, self, input.featured_media).await?;
            let existing = load_post(self, &mut tx, id)
                .await?
                .ok_or(WriteError::NotFound)?;
            let row = build_update(self, &mut tx, &existing, input).await?;
            reject_empty(&row)?;
            update_row(self, &mut tx, id, &row).await?;
            note_publish(
                self,
                &mut tx,
                id,
                &row.post_type,
                &row.status,
                Some(existing.status.as_str()),
            )
            .await?;
            apply_terms(
                self,
                &mut tx,
                id,
                &row.post_type,
                &row.status,
                input,
                Some(existing.status.as_str()),
            )
            .await?;
            if let Some(media) = input.featured_media {
                set_thumbnail(self, &mut tx, id, media).await?;
            }
            if let Some(sticky) = input.sticky {
                set_sticky(self, &mut tx, id, sticky).await?;
            }
            maybe_revision(self, &mut tx, id, &row, input.user_id, &input.home).await?;
            Ok(())
        }
        .await;
        close_write(tx, &saved, result).await
    }

    /// `wp_trash_post`: status, slug suffix, meta, comment state, counts, revision.
    pub async fn trash_post(&self, id: i64, input: &PostInput) -> Result<(), WriteError> {
        let mut tx = self.pool.begin().await?;
        let saved = loosen(&mut tx).await?;
        let result = async {
            let existing = load_post(self, &mut tx, id)
                .await?
                .ok_or(WriteError::NotFound)?;
            if existing.status == "trash" {
                return Err(WriteError::AlreadyTrashed);
            }
            reset_front_page(self, &mut tx, &existing).await?;
            set_sticky(self, &mut tx, id, false).await?;
            add_meta(self, &mut tx, id, "_wp_trash_meta_status", &existing.status).await?;
            add_meta(
                self,
                &mut tx,
                id,
                "_wp_trash_meta_time",
                &input.now_unix.to_string(),
            )
            .await?;
            let desired = existing.slug.clone();
            let mut trashed = input.clone();
            trashed.status = Some("trash".into());
            trashed.slug = Some(trashed_post_name(&desired));
            trashed.title = None;
            trashed.content = None;
            trashed.excerpt = None;
            trashed.date_local = None;
            trashed.date_gmt = None;
            trashed.categories = None;
            trashed.tags = None;
            trashed.featured_media = None;
            trashed.sticky = None;
            let row = build_update(self, &mut tx, &existing, &trashed).await?;
            if !desired.ends_with("__trashed") {
                add_meta(self, &mut tx, id, "_wp_desired_post_slug", &desired).await?;
            }
            update_row(self, &mut tx, id, &row).await?;
            let affected = term_ids_for_object(self, &mut tx, id).await?;
            recount(self, &mut tx, &affected).await?;
            maybe_revision(self, &mut tx, id, &row, input.user_id, &input.home).await?;
            trash_comments(self, &mut tx, id).await?;
            Ok(())
        }
        .await;
        close_write(tx, &saved, result).await
    }

    /// `wp_delete_post` with `$force_delete`. Removes the row and its revisions,
    /// meta, term relationships, and comments, then recounts terms.
    pub async fn delete_post(&self, id: i64) -> Result<(), WriteError> {
        let mut tx = self.pool.begin().await?;
        let saved = loosen(&mut tx).await?;
        let result = async {
            let existing = load_post(self, &mut tx, id)
                .await?
                .ok_or(WriteError::NotFound)?;
            set_sticky(self, &mut tx, id, false).await?;
            reset_front_page(self, &mut tx, &existing).await?;
            let affected = term_ids_for_object(self, &mut tx, id).await?;
            delete_relationships(self, &mut tx, id).await?;
            if existing.post_type == "page" {
                reparent(self, &mut tx, id, existing.parent, "page").await?;
            }
            let revisions = revision_ids(self, &mut tx, id).await?;
            for revision in revisions {
                delete_meta_for(self, &mut tx, revision).await?;
                delete_relationships(self, &mut tx, revision).await?;
                delete_post_row(self, &mut tx, revision).await?;
            }
            reparent(self, &mut tx, id, existing.parent, "attachment").await?;
            delete_comments(self, &mut tx, id).await?;
            delete_meta_for(self, &mut tx, id).await?;
            delete_post_row(self, &mut tx, id).await?;
            recount(self, &mut tx, &affected).await?;
            Ok(())
        }
        .await;
        close_write(tx, &saved, result).await
    }
}

fn reject_empty(row: &RowWrite) -> Result<(), WriteError> {
    if row.title.is_empty() && row.content.is_empty() && row.excerpt.is_empty() {
        Err(WriteError::EmptyContent)
    } else {
        Ok(())
    }
}

async fn loosen(tx: &mut Tx<'_>) -> Result<String, WriteError> {
    let saved: String = sqlx::query_scalar("SELECT @@SESSION.sql_mode")
        .fetch_one(&mut **tx)
        .await?;
    sqlx::query("SET SESSION sql_mode = 'NO_ENGINE_SUBSTITUTION'")
        .execute(&mut **tx)
        .await?;
    Ok(saved)
}

async fn close_write<T>(
    mut tx: Tx<'_>,
    saved: &str,
    result: Result<T, WriteError>,
) -> Result<T, WriteError> {
    let restored = restore_sql_mode(&mut tx, saved).await;
    match (result, restored) {
        (Ok(value), Ok(())) => {
            tx.commit().await?;
            Ok(value)
        }
        (Err(err), _) => Err(err),
        (Ok(_), Err(err)) => Err(err),
    }
}

async fn restore_sql_mode(tx: &mut Tx<'_>, saved: &str) -> Result<(), WriteError> {
    if !saved
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b',' || byte == b'_')
    {
        return Err(WriteError::Database(Error::Message(
            "refusing to restore an unexpected sql_mode".into(),
        )));
    }
    let sql = format!("SET SESSION sql_mode = '{saved}'");
    sqlx::query(&sql).execute(&mut **tx).await?;
    Ok(())
}

/// Keep a floating status on `0000-00-00 00:00:00`. Any other status with an
/// empty GMT column takes `get_gmt_from_date` of the site-local clock.
fn lock_gmt(status: &str, date: &str, date_gmt: String, offset_seconds: i32) -> String {
    if date_floats(status) {
        if date_gmt.is_empty() {
            ZERO_DATE.to_string()
        } else {
            date_gmt
        }
    } else if date_gmt.is_empty() || date_gmt == ZERO_DATE {
        site_local_to_gmt(date, offset_seconds).unwrap_or_else(|| date.to_string())
    } else {
        date_gmt
    }
}

async fn reject_missing_media(
    tx: &mut Tx<'_>,
    db: &Db,
    media: Option<i64>,
) -> Result<(), WriteError> {
    let Some(media) = media else {
        return Ok(());
    };
    if media <= 0 {
        return Ok(());
    }
    let posts = db.table_name("posts");
    let sql = format!("SELECT post_type FROM {posts} WHERE ID = ? LIMIT 1");
    let kind: Option<String> = sqlx::query_scalar(&sql)
        .bind(media)
        .fetch_optional(&mut **tx)
        .await?;
    if kind.as_deref() == Some("attachment") {
        Ok(())
    } else {
        Err(WriteError::InvalidFeaturedMedia)
    }
}

async fn build_insert(db: &Db, tx: &mut Tx<'_>, input: &PostInput) -> Result<RowWrite, WriteError> {
    let title = input.title.clone().unwrap_or_default();
    let content = input.content.clone().unwrap_or_default();
    let excerpt = input.excerpt.clone().unwrap_or_default();
    let mut status = input.status.clone().unwrap_or_else(|| "draft".into());
    let (date, date_gmt) = dates_for_insert(&status, input);
    let date_gmt = lock_gmt(&status, &date, date_gmt, input.site_offset_seconds);
    status = adjust_publish_status(&status, &date_gmt, input.now_unix);
    let parent = input.parent.unwrap_or(0);
    let slug = choose_slug(
        db,
        tx,
        &SlugChoice {
            raw: input.slug.as_deref().unwrap_or(""),
            provided: input.slug.is_some(),
            title: &title,
            status: &status,
            post_type: &input.post_type,
            hierarchical: input.hierarchical,
            post_id: 0,
            parent,
            structure: &input.permalink_structure,
            current: None,
            derive_from_title: input.slug.is_none(),
            restored: false,
        },
    )
    .await?;
    let (modified, modified_gmt) = if date == ZERO_DATE {
        (input.now_local.clone(), input.now_gmt.clone())
    } else {
        (date.clone(), date_gmt.clone())
    };
    let mut password = input.password.clone().unwrap_or_default();
    if status == "private" {
        password.clear();
    }
    Ok(RowWrite {
        author: input.user_id,
        date,
        date_gmt,
        content,
        content_filtered: String::new(),
        title,
        excerpt,
        status,
        post_type: input.post_type.clone(),
        comment_status: input.comment_status.clone().unwrap_or_else(|| {
            default_discussion_status(
                &input.post_type,
                false,
                &input.default_comment_status,
                &input.default_ping_status,
            )
        }),
        ping_status: input.ping_status.clone().unwrap_or_else(|| {
            default_discussion_status(
                &input.post_type,
                true,
                &input.default_comment_status,
                &input.default_ping_status,
            )
        }),
        password,
        slug,
        to_ping: String::new(),
        pinged: String::new(),
        modified,
        modified_gmt,
        parent,
        menu_order: input.menu_order.unwrap_or(0),
        mime_type: String::new(),
        guid: String::new(),
    })
}

fn dates_for_insert(status: &str, input: &PostInput) -> (String, String) {
    match (input.date_local.as_deref(), input.date_gmt.as_deref()) {
        (Some(local), Some(gmt)) if !local.is_empty() && local != ZERO_DATE => {
            let gmt = if gmt.is_empty() || (date_floats(status) && gmt == ZERO_DATE) {
                if date_floats(status) {
                    ZERO_DATE.to_string()
                } else {
                    gmt.to_string()
                }
            } else {
                gmt.to_string()
            };
            (local.to_string(), gmt)
        }
        _ if date_floats(status) => (input.now_local.clone(), ZERO_DATE.to_string()),
        _ => (input.now_local.clone(), input.now_gmt.clone()),
    }
}

async fn build_update(
    db: &Db,
    tx: &mut Tx<'_>,
    existing: &StoredPost,
    input: &PostInput,
) -> Result<RowWrite, WriteError> {
    let title = input
        .title
        .clone()
        .unwrap_or_else(|| existing.title.clone());
    let content = input
        .content
        .clone()
        .unwrap_or_else(|| existing.content.clone());
    let excerpt = input
        .excerpt
        .clone()
        .unwrap_or_else(|| existing.excerpt.clone());
    let mut status = input
        .status
        .clone()
        .unwrap_or_else(|| existing.status.clone());
    let sent_date = input.date_local.is_some() || input.date_gmt.is_some();
    let (date, date_gmt) = if input.reset_date && !sent_date {
        (input.now_local.clone(), ZERO_DATE.to_string())
    } else if sent_date {
        dates_for_insert(&status, input)
    } else if date_floats(&existing.status) && existing.date_gmt == ZERO_DATE {
        // `wp_update_post` refreshes a floating date that the user did not edit.
        (input.now_local.clone(), ZERO_DATE.to_string())
    } else {
        (existing.date.clone(), existing.date_gmt.clone())
    };
    let date_gmt = lock_gmt(&status, &date, date_gmt, input.site_offset_seconds);
    status = adjust_publish_status(&status, &date_gmt, input.now_unix);
    let parent =
        parent_without_loop(db, tx, existing.id, input.parent.unwrap_or(existing.parent)).await?;
    let desired = if existing.status == "trash" && status != "trash" {
        take_desired_slug(db, tx, existing.id).await?
    } else {
        None
    };
    let slug = choose_slug(
        db,
        tx,
        &SlugChoice {
            raw: desired.as_deref().or(input.slug.as_deref()).unwrap_or(""),
            provided: desired.is_none() && input.slug.is_some(),
            title: &title,
            status: &status,
            post_type: &existing.post_type,
            hierarchical: input.hierarchical,
            post_id: existing.id,
            parent,
            structure: &input.permalink_structure,
            current: Some(existing.slug.as_str()),
            derive_from_title: false,
            restored: desired.is_some(),
        },
    )
    .await?;
    let mut password = input
        .password
        .clone()
        .unwrap_or_else(|| existing.password.clone());
    if status == "private" {
        password.clear();
    }
    Ok(RowWrite {
        author: existing.author,
        date,
        date_gmt,
        content,
        content_filtered: existing.content_filtered.clone(),
        title,
        excerpt,
        status,
        post_type: existing.post_type.clone(),
        comment_status: input
            .comment_status
            .clone()
            .unwrap_or_else(|| existing.comment_status.clone()),
        ping_status: input
            .ping_status
            .clone()
            .unwrap_or_else(|| existing.ping_status.clone()),
        password,
        slug,
        to_ping: existing.to_ping.clone(),
        pinged: existing.pinged.clone(),
        modified: input.now_local.clone(),
        modified_gmt: input.now_gmt.clone(),
        parent,
        menu_order: input.menu_order.unwrap_or(existing.menu_order),
        mime_type: existing.mime_type.clone(),
        guid: existing.guid.clone(),
    })
}

async fn choose_slug(
    db: &Db,
    tx: &mut Tx<'_>,
    spec: &SlugChoice<'_>,
) -> Result<String, WriteError> {
    let mut slug = if spec.restored {
        spec.raw.to_string()
    } else if spec.provided {
        sanitize_title(spec.raw)
    } else if let Some(current) = spec.current {
        current.to_string()
    } else if spec.derive_from_title && !date_floats(spec.status) {
        sanitize_title(spec.title)
    } else {
        String::new()
    };
    // Publishing (or any non-floating status) with an empty name takes the title,
    // then the post id. A draft is allowed to keep an empty name.
    if slug.is_empty() && !date_floats(spec.status) {
        slug = sanitize_title(spec.title);
        if slug.is_empty() && spec.post_id > 0 {
            slug = spec.post_id.to_string();
        }
    }
    if slug.is_empty() {
        return Ok(slug);
    }
    if spec.status != "trash" {
        suffix_trashed_names(db, tx, &slug, spec.post_id).await?;
    }
    let taken = taken_slugs(
        db,
        tx,
        spec.post_type,
        spec.hierarchical,
        spec.post_id,
        spec.parent,
    )
    .await?;
    // REST checks an explicit draft or pending slug as `publish` before insert.
    // The desired slug restored on untrash is applied later, with the real status.
    if spec.provided && !spec.restored && matches!(spec.status, "draft" | "pending") {
        slug = unique_post_slug(
            &slug,
            "publish",
            spec.post_type,
            spec.hierarchical,
            spec.structure,
            spec.current,
            |candidate| taken.contains(candidate),
        );
    }
    Ok(unique_post_slug(
        &slug,
        spec.status,
        spec.post_type,
        spec.hierarchical,
        spec.structure,
        spec.current,
        |candidate| taken.contains(candidate),
    ))
}

async fn taken_slugs(
    db: &Db,
    tx: &mut Tx<'_>,
    post_type: &str,
    hierarchical: bool,
    post_id: i64,
    parent: i64,
) -> Result<BTreeSet<String>, WriteError> {
    let posts = db.table_name("posts");
    let sql = if hierarchical {
        format!(
            "SELECT post_name FROM {posts} \
             WHERE post_type IN (?, 'attachment') AND ID <> ? AND post_parent = ?"
        )
    } else {
        format!("SELECT post_name FROM {posts} WHERE post_type = ? AND ID <> ?")
    };
    let mut query = sqlx::query_scalar::<_, String>(&sql)
        .bind(post_type)
        .bind(post_id);
    if hierarchical {
        query = query.bind(parent);
    }
    let names = query.fetch_all(&mut **tx).await?;
    Ok(names.into_iter().collect())
}

async fn finish_empty_slug(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    row: &RowWrite,
    input: &PostInput,
) -> Result<String, WriteError> {
    if !row.slug.is_empty() || date_floats(&row.status) {
        return Ok(row.slug.clone());
    }
    let base = sanitize_title(&row.title);
    let base = if base.is_empty() {
        id.to_string()
    } else {
        base
    };
    let taken = taken_slugs(db, tx, &row.post_type, input.hierarchical, id, row.parent).await?;
    let slug = unique_post_slug(
        &base,
        &row.status,
        &row.post_type,
        input.hierarchical,
        &input.permalink_structure,
        None,
        |candidate| taken.contains(candidate),
    );
    let posts = db.table_name("posts");
    let sql = format!("UPDATE {posts} SET post_name = ? WHERE ID = ?");
    sqlx::query(&sql)
        .bind(&slug)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(slug)
}

async fn insert_row(db: &Db, tx: &mut Tx<'_>, row: &RowWrite) -> Result<i64, WriteError> {
    let posts = db.table_name("posts");
    let sql = format!(
        "INSERT INTO {posts} (\
         post_author, post_date, post_date_gmt, post_content, post_content_filtered, \
         post_title, post_excerpt, post_status, post_type, comment_status, ping_status, \
         post_password, post_name, to_ping, pinged, post_modified, post_modified_gmt, \
         post_parent, menu_order, post_mime_type, guid) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
    );
    let result = sqlx::query(&sql)
        .bind(row.author)
        .bind(&row.date)
        .bind(&row.date_gmt)
        .bind(&row.content)
        .bind(&row.content_filtered)
        .bind(&row.title)
        .bind(&row.excerpt)
        .bind(&row.status)
        .bind(&row.post_type)
        .bind(&row.comment_status)
        .bind(&row.ping_status)
        .bind(&row.password)
        .bind(&row.slug)
        .bind(&row.to_ping)
        .bind(&row.pinged)
        .bind(&row.modified)
        .bind(&row.modified_gmt)
        .bind(row.parent)
        .bind(row.menu_order)
        .bind(&row.mime_type)
        .bind(&row.guid)
        .execute(&mut **tx)
        .await?;
    i64::try_from(result.last_insert_id()).map_err(|err| {
        WriteError::Database(Error::Message(format!(
            "insert id does not fit in i64: {err}"
        )))
    })
}

async fn update_row(db: &Db, tx: &mut Tx<'_>, id: i64, row: &RowWrite) -> Result<(), WriteError> {
    let posts = db.table_name("posts");
    let sql = format!(
        "UPDATE {posts} SET \
         post_author = ?, post_date = ?, post_date_gmt = ?, post_content = ?, \
         post_content_filtered = ?, post_title = ?, post_excerpt = ?, post_status = ?, \
         comment_status = ?, ping_status = ?, post_password = ?, post_name = ?, \
         to_ping = ?, pinged = ?, post_modified = ?, post_modified_gmt = ?, \
         post_parent = ?, menu_order = ?, post_mime_type = ?, guid = ? \
         WHERE ID = ?"
    );
    sqlx::query(&sql)
        .bind(row.author)
        .bind(&row.date)
        .bind(&row.date_gmt)
        .bind(&row.content)
        .bind(&row.content_filtered)
        .bind(&row.title)
        .bind(&row.excerpt)
        .bind(&row.status)
        .bind(&row.comment_status)
        .bind(&row.ping_status)
        .bind(&row.password)
        .bind(&row.slug)
        .bind(&row.to_ping)
        .bind(&row.pinged)
        .bind(&row.modified)
        .bind(&row.modified_gmt)
        .bind(row.parent)
        .bind(row.menu_order)
        .bind(&row.mime_type)
        .bind(&row.guid)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn update_guid(db: &Db, tx: &mut Tx<'_>, id: i64, guid: &str) -> Result<(), WriteError> {
    let posts = db.table_name("posts");
    let sql = format!("UPDATE {posts} SET guid = ? WHERE ID = ?");
    sqlx::query(&sql)
        .bind(guid)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn guid_for(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    row: &RowWrite,
    slug: &str,
    input: &PostInput,
) -> Result<String, WriteError> {
    if row.post_type == "page" {
        let ancestors = ancestor_slugs(db, tx, row.parent).await?;
        let refs: Vec<&str> = ancestors.iter().map(String::as_str).collect();
        return Ok(page_permalink(
            &input.home,
            &input.permalink_structure,
            id,
            &row.status,
            slug,
            &refs,
        ));
    }
    Ok(post_permalink(
        &input.home,
        &input.permalink_structure,
        id,
        &row.status,
        slug,
        &row.date,
    ))
}

async fn ancestor_slugs(
    db: &Db,
    tx: &mut Tx<'_>,
    mut parent: i64,
) -> Result<Vec<String>, WriteError> {
    let posts = db.table_name("posts");
    let sql = format!(
        "SELECT CAST(post_parent AS SIGNED) AS parent, post_name AS slug \
         FROM {posts} WHERE ID = ? LIMIT 1"
    );
    let mut chain = Vec::new();
    let mut seen = BTreeSet::new();
    while parent > 0 && seen.insert(parent) {
        let Some(row) = sqlx::query(&sql)
            .bind(parent)
            .fetch_optional(&mut **tx)
            .await?
        else {
            break;
        };
        let slug: String = row.try_get("slug")?;
        let next: i64 = row.try_get("parent")?;
        chain.push(slug);
        parent = next;
    }
    chain.reverse();
    Ok(chain)
}

async fn apply_terms(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    post_type: &str,
    status: &str,
    input: &PostInput,
    previous_status: Option<&str>,
) -> Result<(), WriteError> {
    if post_type != "post" {
        return Ok(());
    }
    let mut affected = BTreeSet::new();
    if let Some(categories) = &input.categories {
        affected.extend(replace_terms(db, tx, id, "category", categories).await?);
    } else if previous_status.is_none() && status != "auto-draft" {
        affected.extend(replace_terms(db, tx, id, "category", &[input.default_category]).await?);
    }
    if let Some(tags) = &input.tags {
        affected.extend(replace_terms(db, tx, id, "post_tag", tags).await?);
    }
    if previous_status.is_some_and(|previous| previous != status) {
        affected.extend(term_ids_for_object(db, tx, id).await?);
    }
    recount(db, tx, &affected.into_iter().collect::<Vec<_>>()).await
}

async fn replace_terms(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    taxonomy: &str,
    term_ids: &[i64],
) -> Result<Vec<i64>, WriteError> {
    let mut changed = terms_for_taxonomy(db, tx, id, taxonomy).await?;
    let relationships = db.table_name("term_relationships");
    let taxonomy_table = db.table_name("term_taxonomy");
    let delete_sql = format!(
        "DELETE tr FROM {relationships} tr \
         INNER JOIN {taxonomy_table} tt ON tt.term_taxonomy_id = tr.term_taxonomy_id \
         WHERE tr.object_id = ? AND tt.taxonomy = ?"
    );
    sqlx::query(&delete_sql)
        .bind(id)
        .bind(taxonomy)
        .execute(&mut **tx)
        .await?;
    let mut seen = BTreeSet::new();
    for term_id in term_ids {
        if !seen.insert(*term_id) {
            continue;
        }
        let lookup = format!(
            "SELECT CAST(term_taxonomy_id AS SIGNED) FROM {taxonomy_table} \
             WHERE term_id = ? AND taxonomy = ? LIMIT 1"
        );
        let Some(tt) = sqlx::query_scalar::<_, i64>(&lookup)
            .bind(term_id)
            .bind(taxonomy)
            .fetch_optional(&mut **tx)
            .await?
        else {
            continue;
        };
        let insert = format!(
            "INSERT INTO {relationships} (object_id, term_taxonomy_id, term_order) VALUES (?, ?, 0)"
        );
        sqlx::query(&insert)
            .bind(id)
            .bind(tt)
            .execute(&mut **tx)
            .await?;
        changed.push(tt);
    }
    Ok(changed)
}

async fn terms_for_taxonomy(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    taxonomy: &str,
) -> Result<Vec<i64>, WriteError> {
    let relationships = db.table_name("term_relationships");
    let taxonomy_table = db.table_name("term_taxonomy");
    let sql = format!(
        "SELECT CAST(tr.term_taxonomy_id AS SIGNED) FROM {relationships} tr \
         INNER JOIN {taxonomy_table} tt ON tt.term_taxonomy_id = tr.term_taxonomy_id \
         WHERE tr.object_id = ? AND tt.taxonomy = ?"
    );
    Ok(sqlx::query_scalar(&sql)
        .bind(id)
        .bind(taxonomy)
        .fetch_all(&mut **tx)
        .await?)
}

async fn term_ids_for_object(db: &Db, tx: &mut Tx<'_>, id: i64) -> Result<Vec<i64>, WriteError> {
    let relationships = db.table_name("term_relationships");
    let sql =
        format!("SELECT CAST(term_taxonomy_id AS SIGNED) FROM {relationships} WHERE object_id = ?");
    Ok(sqlx::query_scalar(&sql)
        .bind(id)
        .fetch_all(&mut **tx)
        .await?)
}

async fn recount(db: &Db, tx: &mut Tx<'_>, ids: &[i64]) -> Result<(), WriteError> {
    let relationships = db.table_name("term_relationships");
    let posts = db.table_name("posts");
    let taxonomy = db.table_name("term_taxonomy");
    let count_sql = format!(
        "SELECT CAST(COUNT(*) AS SIGNED) FROM {relationships} tr \
         INNER JOIN {posts} p ON p.ID = tr.object_id \
         WHERE tr.term_taxonomy_id = ? AND p.post_status = 'publish' AND p.post_type = 'post'"
    );
    let update_sql = format!("UPDATE {taxonomy} SET count = ? WHERE term_taxonomy_id = ?");
    let mut seen = BTreeSet::new();
    for id in ids {
        if !seen.insert(*id) {
            continue;
        }
        let count: i64 = sqlx::query_scalar(&count_sql)
            .bind(id)
            .fetch_one(&mut **tx)
            .await?;
        sqlx::query(&update_sql)
            .bind(count)
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn set_thumbnail(db: &Db, tx: &mut Tx<'_>, id: i64, media: i64) -> Result<(), WriteError> {
    if media <= 0 {
        delete_meta(db, tx, id, "_thumbnail_id").await?;
        return Ok(());
    }
    upsert_meta(db, tx, id, "_thumbnail_id", &media.to_string()).await
}

async fn set_sticky(db: &Db, tx: &mut Tx<'_>, id: i64, sticky: bool) -> Result<(), WriteError> {
    let options = db.table_name("options");
    let sql =
        format!("SELECT option_value FROM {options} WHERE option_name = 'sticky_posts' LIMIT 1");
    let current: Option<String> = sqlx::query_scalar(&sql).fetch_optional(&mut **tx).await?;
    let mut ids = sticky_ids(current.as_deref());
    let before = ids.clone();
    if sticky {
        if !ids.contains(&id) {
            ids.push(id);
        }
    } else {
        ids.retain(|existing| *existing != id);
    }
    if ids == before {
        return Ok(());
    }
    let value = php_bytes(&PhpValue::Array(
        ids.iter()
            .enumerate()
            .map(|(index, sticky_id)| {
                (
                    PhpKey::Int(i64::try_from(index).unwrap_or(0)),
                    PhpValue::Int(*sticky_id),
                )
            })
            .collect(),
    ))?;
    let update =
        format!("UPDATE {options} SET option_value = ? WHERE option_name = 'sticky_posts'");
    let result = sqlx::query(&update).bind(&value).execute(&mut **tx).await?;
    if result.rows_affected() == 0 {
        let insert = format!(
            "INSERT INTO {options} (option_name, option_value, autoload) \
             VALUES ('sticky_posts', ?, 'auto')"
        );
        sqlx::query(&insert).bind(&value).execute(&mut **tx).await?;
    }
    Ok(())
}

fn php_bytes(value: &PhpValue) -> Result<String, WriteError> {
    match maybe_serialize(value) {
        wp_core::php::MaybeSerialized::Serialized(bytes) => String::from_utf8(bytes)
            .map_err(|err| WriteError::Database(Error::Message(err.to_string()))),
        wp_core::php::MaybeSerialized::Value(PhpValue::String(bytes)) => {
            String::from_utf8(bytes.clone())
                .map_err(|err| WriteError::Database(Error::Message(err.to_string())))
        }
        wp_core::php::MaybeSerialized::Value(PhpValue::Int(number)) => Ok(number.to_string()),
        wp_core::php::MaybeSerialized::Value(_) => Ok(String::new()),
    }
}

async fn maybe_revision(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    row: &RowWrite,
    user_id: i64,
    home: &str,
) -> Result<(), WriteError> {
    if row.post_type != "post" && row.post_type != "page" {
        return Ok(());
    }
    if row.status == "auto-draft" {
        return Ok(());
    }
    let latest = latest_revision(db, tx, id).await?;
    let changed = revision_fields_changed(
        latest
            .as_ref()
            .map(|(title, content, excerpt)| (title.as_str(), content.as_str(), excerpt.as_str())),
        &row.title,
        &row.content,
        &row.excerpt,
    );
    if !changed {
        return Ok(());
    }
    let revision = RowWrite {
        author: user_id,
        date: row.modified.clone(),
        date_gmt: row.modified_gmt.clone(),
        content: row.content.clone(),
        content_filtered: String::new(),
        title: row.title.clone(),
        excerpt: row.excerpt.clone(),
        status: "inherit".into(),
        post_type: "revision".into(),
        comment_status: "closed".into(),
        ping_status: "closed".into(),
        password: String::new(),
        slug: format!("{id}-revision-v1"),
        to_ping: String::new(),
        pinged: String::new(),
        modified: row.modified.clone(),
        modified_gmt: row.modified_gmt.clone(),
        parent: id,
        menu_order: 0,
        mime_type: String::new(),
        guid: String::new(),
    };
    let revision_id = insert_row(db, tx, &revision).await?;
    let guid = format!("{}/?p={revision_id}", home.trim_end_matches('/'));
    update_guid(db, tx, revision_id, &guid).await
}

async fn latest_revision(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
) -> Result<Option<(String, String, String)>, WriteError> {
    let posts = db.table_name("posts");
    let sql = format!(
        "SELECT post_title, post_content, post_excerpt, post_name FROM {posts} \
         WHERE post_parent = ? AND post_type = 'revision' \
         ORDER BY post_date DESC, ID DESC"
    );
    let rows = sqlx::query(&sql).bind(id).fetch_all(&mut **tx).await?;
    let needle = format!("{id}-revision");
    for row in rows {
        let name: String = row.try_get("post_name")?;
        if !name.starts_with(&needle) {
            continue;
        }
        return Ok(Some((
            row.try_get("post_title")?,
            row.try_get("post_content")?,
            row.try_get("post_excerpt")?,
        )));
    }
    Ok(None)
}

async fn trash_comments(db: &Db, tx: &mut Tx<'_>, id: i64) -> Result<(), WriteError> {
    let comments = db.table_name("comments");
    let sql = format!(
        "SELECT CAST(comment_ID AS SIGNED) AS id, comment_approved AS status \
         FROM {comments} WHERE comment_post_ID = ? ORDER BY comment_ID"
    );
    let rows = sqlx::query(&sql).bind(id).fetch_all(&mut **tx).await?;
    if rows.is_empty() {
        return Ok(());
    }
    let mut pairs = Vec::new();
    for row in &rows {
        let comment_id: i64 = row.try_get("id")?;
        let status: String = row.try_get("status")?;
        pairs.push((comment_id, status));
    }
    let update = format!(
        "UPDATE {comments} SET comment_approved = 'post-trashed' WHERE comment_post_ID = ?"
    );
    sqlx::query(&update).bind(id).execute(&mut **tx).await?;
    let items = pairs
        .iter()
        .map(|(comment_id, status)| {
            (
                PhpKey::Int(*comment_id),
                PhpValue::String(status.as_bytes().to_vec()),
            )
        })
        .collect();
    let stored = php_bytes(&PhpValue::Array(items))?;
    add_meta(db, tx, id, "_wp_trash_meta_comments_status", &stored).await
}

async fn add_meta_unique(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    key: &str,
    value: &str,
) -> Result<(), WriteError> {
    if read_meta(db, tx, id, key).await?.is_some() {
        return Ok(());
    }
    add_meta(db, tx, id, key, value).await
}

async fn add_meta(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    key: &str,
    value: &str,
) -> Result<(), WriteError> {
    let meta = db.table_name("postmeta");
    let sql = format!("INSERT INTO {meta} (post_id, meta_key, meta_value) VALUES (?, ?, ?)");
    sqlx::query(&sql)
        .bind(id)
        .bind(key)
        .bind(value)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn upsert_meta(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    key: &str,
    value: &str,
) -> Result<(), WriteError> {
    let meta = db.table_name("postmeta");
    let update = format!("UPDATE {meta} SET meta_value = ? WHERE post_id = ? AND meta_key = ?");
    let result = sqlx::query(&update)
        .bind(value)
        .bind(id)
        .bind(key)
        .execute(&mut **tx)
        .await?;
    if result.rows_affected() == 0 {
        add_meta(db, tx, id, key, value).await?;
    }
    Ok(())
}

async fn delete_meta(db: &Db, tx: &mut Tx<'_>, id: i64, key: &str) -> Result<(), WriteError> {
    let meta = db.table_name("postmeta");
    let sql = format!("DELETE FROM {meta} WHERE post_id = ? AND meta_key = ?");
    sqlx::query(&sql)
        .bind(id)
        .bind(key)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn delete_meta_for(db: &Db, tx: &mut Tx<'_>, id: i64) -> Result<(), WriteError> {
    let meta = db.table_name("postmeta");
    let sql = format!("DELETE FROM {meta} WHERE post_id = ?");
    sqlx::query(&sql).bind(id).execute(&mut **tx).await?;
    Ok(())
}

async fn delete_relationships(db: &Db, tx: &mut Tx<'_>, id: i64) -> Result<(), WriteError> {
    let relationships = db.table_name("term_relationships");
    let sql = format!("DELETE FROM {relationships} WHERE object_id = ?");
    sqlx::query(&sql).bind(id).execute(&mut **tx).await?;
    Ok(())
}

async fn delete_post_row(db: &Db, tx: &mut Tx<'_>, id: i64) -> Result<(), WriteError> {
    let posts = db.table_name("posts");
    let sql = format!("DELETE FROM {posts} WHERE ID = ?");
    sqlx::query(&sql).bind(id).execute(&mut **tx).await?;
    Ok(())
}

async fn reparent(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    new_parent: i64,
    post_type: &str,
) -> Result<(), WriteError> {
    let posts = db.table_name("posts");
    let sql = format!("UPDATE {posts} SET post_parent = ? WHERE post_parent = ? AND post_type = ?");
    sqlx::query(&sql)
        .bind(new_parent)
        .bind(id)
        .bind(post_type)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn revision_ids(db: &Db, tx: &mut Tx<'_>, id: i64) -> Result<Vec<i64>, WriteError> {
    let posts = db.table_name("posts");
    let sql = format!(
        "SELECT CAST(ID AS SIGNED) FROM {posts} \
         WHERE post_parent = ? AND post_type = 'revision' ORDER BY ID DESC"
    );
    Ok(sqlx::query_scalar(&sql)
        .bind(id)
        .fetch_all(&mut **tx)
        .await?)
}

async fn delete_comments(db: &Db, tx: &mut Tx<'_>, id: i64) -> Result<(), WriteError> {
    let comments = db.table_name("comments");
    let meta = db.table_name("commentmeta");
    let ids_sql =
        format!("SELECT CAST(comment_ID AS SIGNED) FROM {comments} WHERE comment_post_ID = ?");
    let ids: Vec<i64> = sqlx::query_scalar(&ids_sql)
        .bind(id)
        .fetch_all(&mut **tx)
        .await?;
    if ids.is_empty() {
        return Ok(());
    }
    let marks = vec!["?"; ids.len()].join(", ");
    let delete_meta = format!("DELETE FROM {meta} WHERE comment_id IN ({marks})");
    let mut query = sqlx::query(&delete_meta);
    for comment_id in &ids {
        query = query.bind(comment_id);
    }
    query.execute(&mut **tx).await?;
    let delete_comments = format!("DELETE FROM {comments} WHERE comment_post_ID = ?");
    sqlx::query(&delete_comments)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn reset_front_page(db: &Db, tx: &mut Tx<'_>, post: &StoredPost) -> Result<(), WriteError> {
    if post.post_type != "page" {
        return Ok(());
    }
    let id = post.id.to_string();
    if option_value(db, tx, "page_on_front").await?.as_deref() == Some(id.as_str()) {
        set_option(db, tx, "show_on_front", "posts").await?;
        set_option(db, tx, "page_on_front", "0").await?;
    }
    if option_value(db, tx, "page_for_posts").await?.as_deref() == Some(id.as_str()) {
        set_option(db, tx, "page_for_posts", "0").await?;
    }
    Ok(())
}

async fn option_value(db: &Db, tx: &mut Tx<'_>, name: &str) -> Result<Option<String>, WriteError> {
    let options = db.table_name("options");
    let sql = format!("SELECT option_value FROM {options} WHERE option_name = ? LIMIT 1");
    Ok(sqlx::query_scalar(&sql)
        .bind(name)
        .fetch_optional(&mut **tx)
        .await?)
}

async fn set_option(db: &Db, tx: &mut Tx<'_>, name: &str, value: &str) -> Result<(), WriteError> {
    let options = db.table_name("options");
    let update = format!("UPDATE {options} SET option_value = ? WHERE option_name = ?");
    sqlx::query(&update)
        .bind(value)
        .bind(name)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// `wp_add_trashed_suffix_to_post_name_for_trashed_posts`.
///
/// A trashed row whose current name is this slug is renamed so the new row can
/// keep it. Rows that already end in `__trashed` are left alone.
async fn suffix_trashed_names(
    db: &Db,
    tx: &mut Tx<'_>,
    slug: &str,
    post_id: i64,
) -> Result<(), WriteError> {
    let posts = db.table_name("posts");
    let sql = format!(
        "SELECT CAST(ID AS SIGNED) AS id, post_name FROM {posts} \
         WHERE post_name = ? AND post_status = 'trash' AND ID <> ?"
    );
    let rows = sqlx::query(&sql)
        .bind(slug)
        .bind(post_id)
        .fetch_all(&mut **tx)
        .await?;
    for row in rows {
        let id: i64 = row.try_get("id")?;
        let name: String = row.try_get("post_name")?;
        if name.ends_with("__trashed") {
            continue;
        }
        add_meta(db, tx, id, "_wp_desired_post_slug", &name).await?;
        let renamed = trashed_post_name(&name);
        let update = format!("UPDATE {posts} SET post_name = ? WHERE ID = ?");
        sqlx::query(&update)
            .bind(&renamed)
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

/// Drop `_wp_desired_post_slug` and return it when a trashed post leaves trash.
async fn take_desired_slug(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
) -> Result<Option<String>, WriteError> {
    let Some(desired) = read_meta(db, tx, id, "_wp_desired_post_slug").await? else {
        return Ok(None);
    };
    delete_meta(db, tx, id, "_wp_desired_post_slug").await?;
    if desired.is_empty() {
        Ok(None)
    } else {
        Ok(Some(desired))
    }
}

async fn read_meta(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    key: &str,
) -> Result<Option<String>, WriteError> {
    let meta = db.table_name("postmeta");
    let sql = format!("SELECT meta_value FROM {meta} WHERE post_id = ? AND meta_key = ? LIMIT 1");
    Ok(sqlx::query_scalar(&sql)
        .bind(id)
        .bind(key)
        .fetch_optional(&mut **tx)
        .await?)
}

/// `wp_check_post_hierarchy_for_loops` for the post being saved.
///
/// A parent chain that reaches this post becomes `0`. A cycle that does not
/// include this post is left as stored. See `reference/spec/QUESTIONS.md`.
async fn parent_without_loop(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    parent: i64,
) -> Result<i64, WriteError> {
    if parent <= 0 || id <= 0 {
        return Ok(parent.max(0));
    }
    if parent == id {
        return Ok(0);
    }
    let posts = db.table_name("posts");
    let sql = format!("SELECT CAST(post_parent AS SIGNED) FROM {posts} WHERE ID = ? LIMIT 1");
    let mut seen = BTreeSet::new();
    let mut cursor = parent;
    while cursor > 0 {
        if cursor == id {
            return Ok(0);
        }
        if !seen.insert(cursor) {
            return Ok(parent);
        }
        let next: Option<i64> = sqlx::query_scalar(&sql)
            .bind(cursor)
            .fetch_optional(&mut **tx)
            .await?;
        cursor = next.unwrap_or(0);
    }
    Ok(parent)
}

/// `_publish_post_hook`: unique `_encloseme`, and `_pingme` when pingbacks default on.
async fn note_publish(
    db: &Db,
    tx: &mut Tx<'_>,
    id: i64,
    post_type: &str,
    status: &str,
    previous: Option<&str>,
) -> Result<(), WriteError> {
    if post_type != "post" || status != "publish" || previous == Some("publish") {
        return Ok(());
    }
    add_meta_unique(db, tx, id, "_encloseme", "1").await?;
    let flag = option_value(db, tx, "default_pingback_flag").await?;
    if matches!(flag.as_deref(), Some(value) if !value.is_empty() && value != "0") {
        add_meta_unique(db, tx, id, "_pingme", "1").await?;
    }
    Ok(())
}

async fn load_post(db: &Db, tx: &mut Tx<'_>, id: i64) -> Result<Option<StoredPost>, WriteError> {
    let posts = db.table_name("posts");
    let sql = format!(
        "SELECT CAST(ID AS SIGNED) AS id, CAST(post_author AS SIGNED) AS author, \
         IFNULL(DATE_FORMAT(post_date, '%Y-%m-%d %H:%i:%s'), '0000-00-00 00:00:00') AS date, \
         IFNULL(DATE_FORMAT(post_date_gmt, '%Y-%m-%d %H:%i:%s'), '0000-00-00 00:00:00') AS date_gmt, \
         post_content AS content, post_content_filtered AS content_filtered, \
         post_title AS title, post_excerpt AS excerpt, post_status AS status, \
         post_type, comment_status, ping_status, post_password AS password, \
         post_name AS slug, to_ping, pinged, CAST(post_parent AS SIGNED) AS parent, \
         CAST(menu_order AS SIGNED) AS menu_order, post_mime_type AS mime_type, guid \
         FROM {posts} WHERE ID = ? LIMIT 1"
    );
    let Some(row) = sqlx::query(&sql).bind(id).fetch_optional(&mut **tx).await? else {
        return Ok(None);
    };
    Ok(Some(StoredPost {
        id: row.try_get("id")?,
        author: row.try_get("author")?,
        date: row.try_get("date")?,
        date_gmt: row.try_get("date_gmt")?,
        content: row.try_get("content")?,
        content_filtered: row.try_get("content_filtered")?,
        title: row.try_get("title")?,
        excerpt: row.try_get("excerpt")?,
        status: row.try_get("status")?,
        post_type: row.try_get("post_type")?,
        comment_status: row.try_get("comment_status")?,
        ping_status: row.try_get("ping_status")?,
        password: row.try_get("password")?,
        slug: row.try_get("slug")?,
        to_ping: row.try_get("to_ping")?,
        pinged: row.try_get("pinged")?,
        parent: row.try_get("parent")?,
        menu_order: row.try_get("menu_order")?,
        mime_type: row.try_get("mime_type")?,
        guid: row.try_get("guid")?,
    }))
}

/// Tables a write fixture compares. Clocks are left as stored; the test treats
/// `<now>` and `<time>` in the golden file as wildcards.
#[cfg(any(test, feature = "testing"))]
pub async fn captured_rows(db: &Db) -> Result<serde_json::Value, Error> {
    use serde_json::json;
    let posts = fetch_table(
        db,
        &format!(
            "SELECT CAST(ID AS SIGNED) AS ID, CAST(post_author AS SIGNED) AS post_author, \
             IFNULL(DATE_FORMAT(post_date, '%Y-%m-%d %H:%i:%s'), '0000-00-00 00:00:00') AS post_date, \
             IFNULL(DATE_FORMAT(post_date_gmt, '%Y-%m-%d %H:%i:%s'), '0000-00-00 00:00:00') AS post_date_gmt, \
             post_content, post_title, post_excerpt, post_status, comment_status, ping_status, \
             post_password, post_name, to_ping, pinged, \
             IFNULL(DATE_FORMAT(post_modified, '%Y-%m-%d %H:%i:%s'), '0000-00-00 00:00:00') AS post_modified, \
             IFNULL(DATE_FORMAT(post_modified_gmt, '%Y-%m-%d %H:%i:%s'), '0000-00-00 00:00:00') AS post_modified_gmt, \
             post_content_filtered, CAST(post_parent AS SIGNED) AS post_parent, guid, \
             CAST(menu_order AS SIGNED) AS menu_order, post_type, post_mime_type, \
             CAST(comment_count AS SIGNED) AS comment_count \
             FROM {} ORDER BY ID",
            db.table_name("posts")
        ),
        &[
            "ID",
            "post_author",
            "post_date",
            "post_date_gmt",
            "post_content",
            "post_title",
            "post_excerpt",
            "post_status",
            "comment_status",
            "ping_status",
            "post_password",
            "post_name",
            "to_ping",
            "pinged",
            "post_modified",
            "post_modified_gmt",
            "post_content_filtered",
            "post_parent",
            "guid",
            "menu_order",
            "post_type",
            "post_mime_type",
            "comment_count",
        ],
        &["ID", "post_author", "post_parent", "menu_order", "comment_count"],
    )
    .await?;
    let postmeta = fetch_table(
        db,
        &format!(
            "SELECT CAST(meta_id AS SIGNED) AS meta_id, CAST(post_id AS SIGNED) AS post_id, \
             meta_key, meta_value FROM {} ORDER BY meta_id",
            db.table_name("postmeta")
        ),
        &["meta_id", "post_id", "meta_key", "meta_value"],
        &["meta_id", "post_id"],
    )
    .await?;
    let relationships = fetch_table(
        db,
        &format!(
            "SELECT CAST(object_id AS SIGNED) AS object_id, \
             CAST(term_taxonomy_id AS SIGNED) AS term_taxonomy_id, \
             CAST(term_order AS SIGNED) AS term_order \
             FROM {} ORDER BY object_id, term_taxonomy_id",
            db.table_name("term_relationships")
        ),
        &["object_id", "term_taxonomy_id", "term_order"],
        &["object_id", "term_taxonomy_id", "term_order"],
    )
    .await?;
    let taxonomy = fetch_table(
        db,
        &format!(
            "SELECT CAST(term_taxonomy_id AS SIGNED) AS term_taxonomy_id, \
             CAST(term_id AS SIGNED) AS term_id, taxonomy, description, \
             CAST(parent AS SIGNED) AS parent, CAST(count AS SIGNED) AS count \
             FROM {} ORDER BY term_taxonomy_id",
            db.table_name("term_taxonomy")
        ),
        &[
            "term_taxonomy_id",
            "term_id",
            "taxonomy",
            "description",
            "parent",
            "count",
        ],
        &["term_taxonomy_id", "term_id", "parent", "count"],
    )
    .await?;
    let comments = fetch_table(
        db,
        &format!(
            "SELECT CAST(comment_ID AS SIGNED) AS comment_ID, \
             CAST(comment_post_ID AS SIGNED) AS comment_post_ID, comment_author, \
             comment_author_email, comment_author_url, comment_author_IP, \
             IFNULL(DATE_FORMAT(comment_date, '%Y-%m-%d %H:%i:%s'), '0000-00-00 00:00:00') AS comment_date, \
             IFNULL(DATE_FORMAT(comment_date_gmt, '%Y-%m-%d %H:%i:%s'), '0000-00-00 00:00:00') AS comment_date_gmt, \
             comment_content, CAST(comment_karma AS SIGNED) AS comment_karma, comment_approved, \
             comment_agent, comment_type, CAST(comment_parent AS SIGNED) AS comment_parent, \
             CAST(user_id AS SIGNED) AS user_id \
             FROM {} ORDER BY comment_ID",
            db.table_name("comments")
        ),
        &[
            "comment_ID",
            "comment_post_ID",
            "comment_author",
            "comment_author_email",
            "comment_author_url",
            "comment_author_IP",
            "comment_date",
            "comment_date_gmt",
            "comment_content",
            "comment_karma",
            "comment_approved",
            "comment_agent",
            "comment_type",
            "comment_parent",
            "user_id",
        ],
        &[
            "comment_ID",
            "comment_post_ID",
            "comment_karma",
            "comment_parent",
            "user_id",
        ],
    )
    .await?;
    let commentmeta = fetch_table(
        db,
        &format!(
            "SELECT CAST(meta_id AS SIGNED) AS meta_id, CAST(comment_id AS SIGNED) AS comment_id, \
             meta_key, meta_value FROM {} ORDER BY meta_id",
            db.table_name("commentmeta")
        ),
        &["meta_id", "comment_id", "meta_key", "meta_value"],
        &["meta_id", "comment_id"],
    )
    .await?;
    let options = db.table_name("options");
    let sticky_sql =
        format!("SELECT option_value FROM {options} WHERE option_name = 'sticky_posts' LIMIT 1");
    let sticky: Option<String> = sqlx::query_scalar(&sticky_sql)
        .fetch_optional(&db.pool)
        .await?;
    Ok(json!({
        "posts": posts,
        "postmeta": postmeta,
        "term_relationships": relationships,
        "term_taxonomy": taxonomy,
        "comments": comments,
        "commentmeta": commentmeta,
        "sticky_posts": sticky.unwrap_or_default(),
    }))
}

#[cfg(any(test, feature = "testing"))]
async fn fetch_table(
    db: &Db,
    sql: &str,
    columns: &[&str],
    ints: &[&str],
) -> Result<serde_json::Value, Error> {
    use serde_json::{Map, Value};
    let rows = sqlx::query(sql).fetch_all(&db.pool).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let mut object = Map::new();
        for column in columns {
            let value = if ints.contains(column) {
                let number: i64 = row.try_get(*column)?;
                Value::from(number)
            } else {
                let text: Option<String> = row.try_get(*column)?;
                text.map(Value::String).unwrap_or(Value::Null)
            };
            object.insert((*column).to_string(), value);
        }
        out.push(Value::Object(object));
    }
    Ok(serde_json::Value::Array(out))
}
