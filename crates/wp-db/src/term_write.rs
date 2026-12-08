//! Insert, update, and delete for categories and tags.
//!
//! One call is one transaction. Table names come from the validated prefix.
//! Caller values are bound parameters. Deleting a category reassigns its
//! objects to the default category and moves its children up to its parent,
//! which is what `wp_delete_term` does.

use crate::Db;
use crate::error::Error;
use sqlx::Row;
use std::collections::{BTreeMap, BTreeSet};
use wp_core::term::unique_term_slug;

/// Failure of a term write.
#[derive(Debug)]
pub enum TermWriteError {
    Database(Error),
    /// `wp_insert_term` rejected the name. `hierarchical` selects the message.
    Duplicate {
        id: i64,
        hierarchical: bool,
    },
    /// Explicit slug already used in this taxonomy, and the parent did not change.
    DuplicateSlug {
        slug: String,
    },
    /// `parent` is not a term in this taxonomy.
    MissingParent,
    NotFound,
    /// The default category cannot be deleted. `wp_delete_term` returns 0.
    DefaultCategory,
}

impl From<Error> for TermWriteError {
    fn from(err: Error) -> Self {
        Self::Database(err)
    }
}

impl From<sqlx::Error> for TermWriteError {
    fn from(err: sqlx::Error) -> Self {
        Self::Database(err.into())
    }
}

/// Fields for a new term. `name` is already sanitised. `slug` is empty when
/// the caller wants the term id used as the slug. `slug_provided` is false
/// when the request omitted `slug` or it sanitised to empty, which is when
/// `wp_insert_term` treats any sibling name match as `term_exists`.
#[derive(Debug, Clone)]
pub struct NewTerm {
    pub taxonomy: String,
    pub name: String,
    pub slug: String,
    pub slug_provided: bool,
    pub description: String,
    pub parent: i64,
}

/// Fields a term update may change. `None` leaves the stored value.
#[derive(Debug, Clone)]
pub struct TermChanges {
    pub taxonomy: String,
    pub name: Option<String>,
    pub slug: Option<String>,
    pub description: Option<String>,
    pub parent: Option<i64>,
}

type Tx<'c> = sqlx::Transaction<'c, sqlx::MySql>;

impl Db {
    /// `wp_insert_term` for `category` or `post_tag`.
    pub async fn insert_term(&self, input: &NewTerm) -> Result<i64, TermWriteError> {
        let mut tx = self.pool.begin().await?;
        let parent = self
            .checked_parent(&mut tx, &input.taxonomy, input.parent, None)
            .await?;
        if let Some(existing) = self.insert_duplicate(&mut tx, input, parent).await? {
            return Err(TermWriteError::Duplicate {
                id: existing,
                hierarchical: input.taxonomy == "category",
            });
        }
        let slug = self
            .unique_slug(&mut tx, &input.taxonomy, &input.slug, 0)
            .await?;
        let terms = self.table_name("terms");
        let insert_term = format!("INSERT INTO {terms} (name, slug, term_group) VALUES (?, ?, 0)");
        let result = sqlx::query(&insert_term)
            .bind(&input.name)
            .bind(&slug)
            .execute(&mut *tx)
            .await?;
        let id = insert_id(result)?;
        if slug.is_empty() {
            let id_slug = self
                .unique_slug(&mut tx, &input.taxonomy, &id.to_string(), id)
                .await?;
            let update = format!("UPDATE {terms} SET slug = ? WHERE term_id = ?");
            sqlx::query(&update)
                .bind(&id_slug)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        let taxonomy = self.table_name("term_taxonomy");
        let insert_tax = format!(
            "INSERT INTO {taxonomy} (term_id, taxonomy, description, parent, count) \
             VALUES (?, ?, ?, ?, 0)"
        );
        sqlx::query(&insert_tax)
            .bind(id)
            .bind(&input.taxonomy)
            .bind(&input.description)
            .bind(parent)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(id)
    }

    /// `wp_update_term`. A parent that is this term or its descendant becomes 0.
    pub async fn update_term(&self, id: i64, input: &TermChanges) -> Result<(), TermWriteError> {
        if id <= 0 {
            return Err(TermWriteError::NotFound);
        }
        let mut tx = self.pool.begin().await?;
        let current = self
            .stored_term(&mut tx, &input.taxonomy, id)
            .await?
            .ok_or(TermWriteError::NotFound)?;
        let parent = if let Some(parent) = input.parent {
            let checked = self
                .checked_parent(&mut tx, &input.taxonomy, parent, Some(id))
                .await?;
            self.acyclic_parent(&mut tx, &input.taxonomy, id, checked)
                .await?
        } else {
            current.parent
        };
        let name = input.name.clone().unwrap_or(current.name);
        // `wp_update_term` does not reject a duplicate name. An explicit slug
        // that another term already uses is `duplicate_term_slug` when the
        // parent stays the same, and is suffixed when the parent changes.
        let slug = if let Some(slug) = &input.slug {
            match self
                .slug_owner(&mut tx, &input.taxonomy, slug, None)
                .await?
            {
                Some(owner) if owner != id && parent == current.parent => {
                    return Err(TermWriteError::DuplicateSlug { slug: slug.clone() });
                }
                _ => self.unique_slug(&mut tx, &input.taxonomy, slug, id).await?,
            }
        } else {
            current.slug
        };
        let description = input.description.clone().unwrap_or(current.description);
        let terms = self.table_name("terms");
        let taxonomy = self.table_name("term_taxonomy");
        let update_term = format!("UPDATE {terms} SET name = ?, slug = ? WHERE term_id = ?");
        sqlx::query(&update_term)
            .bind(&name)
            .bind(&slug)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let update_tax = format!(
            "UPDATE {taxonomy} SET description = ?, parent = ? \
             WHERE term_id = ? AND taxonomy = ?"
        );
        sqlx::query(&update_tax)
            .bind(&description)
            .bind(parent)
            .bind(id)
            .bind(&input.taxonomy)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `wp_delete_term`. Categories reassign objects to `default_category`.
    pub async fn delete_term(&self, id: i64, taxonomy_name: &str) -> Result<(), TermWriteError> {
        if id <= 0 {
            return Err(TermWriteError::NotFound);
        }
        let mut tx = self.pool.begin().await?;
        let current = self
            .stored_term(&mut tx, taxonomy_name, id)
            .await?
            .ok_or(TermWriteError::NotFound)?;
        let default_tt = if taxonomy_name == "category" {
            let default_id = self.default_category_id(&mut tx).await?;
            if default_id == id {
                return Err(TermWriteError::DefaultCategory);
            }
            if default_id > 0 {
                self.taxonomy_id(&mut tx, "category", default_id).await?
            } else {
                None
            }
        } else {
            None
        };
        let taxonomy = self.table_name("term_taxonomy");
        let reparent =
            format!("UPDATE {taxonomy} SET parent = ? WHERE taxonomy = ? AND parent = ?");
        sqlx::query(&reparent)
            .bind(current.parent)
            .bind(taxonomy_name)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if let Some(default_tt) = default_tt {
            self.reassign_objects(&mut tx, taxonomy_name, current.tt_id, default_tt)
                .await?;
            self.recount(&mut tx, default_tt).await?;
        }
        let relationships = self.table_name("term_relationships");
        let delete_rels = format!("DELETE FROM {relationships} WHERE term_taxonomy_id = ?");
        sqlx::query(&delete_rels)
            .bind(current.tt_id)
            .execute(&mut *tx)
            .await?;
        let termmeta = self.table_name("termmeta");
        let delete_meta = format!("DELETE FROM {termmeta} WHERE term_id = ?");
        sqlx::query(&delete_meta).bind(id).execute(&mut *tx).await?;
        let delete_tax = format!("DELETE FROM {taxonomy} WHERE term_taxonomy_id = ?");
        sqlx::query(&delete_tax)
            .bind(current.tt_id)
            .execute(&mut *tx)
            .await?;
        let terms = self.table_name("terms");
        let still = format!("SELECT 1 FROM {taxonomy} WHERE term_id = ? LIMIT 1");
        let shared: Option<i64> = sqlx::query_scalar(&still)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        if shared.is_none() {
            let delete_term = format!("DELETE FROM {terms} WHERE term_id = ?");
            sqlx::query(&delete_term).bind(id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn stored_term(
        &self,
        tx: &mut Tx<'_>,
        taxonomy: &str,
        id: i64,
    ) -> Result<Option<StoredTerm>, TermWriteError> {
        let terms = self.table_name("terms");
        let tax = self.table_name("term_taxonomy");
        let sql = format!(
            "SELECT CAST(tt.term_taxonomy_id AS SIGNED) AS tt_id, t.name AS name, \
             t.slug AS slug, tt.description AS description, \
             CAST(tt.parent AS SIGNED) AS parent \
             FROM {terms} t INNER JOIN {tax} tt ON t.term_id = tt.term_id \
             WHERE t.term_id = ? AND tt.taxonomy = ? LIMIT 1"
        );
        let row = sqlx::query(&sql)
            .bind(id)
            .bind(taxonomy)
            .fetch_optional(&mut **tx)
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(StoredTerm {
            tt_id: row.try_get("tt_id")?,
            name: row.try_get("name")?,
            slug: row.try_get("slug")?,
            description: row.try_get("description")?,
            parent: row.try_get("parent")?,
        }))
    }

    async fn checked_parent(
        &self,
        tx: &mut Tx<'_>,
        taxonomy: &str,
        parent: i64,
        updating: Option<i64>,
    ) -> Result<i64, TermWriteError> {
        if parent <= 0 {
            return Ok(0);
        }
        if updating == Some(parent) {
            return Ok(parent);
        }
        let tax = self.table_name("term_taxonomy");
        let sql = format!("SELECT 1 FROM {tax} WHERE term_id = ? AND taxonomy = ? LIMIT 1");
        let found: Option<i64> = sqlx::query_scalar(&sql)
            .bind(parent)
            .bind(taxonomy)
            .fetch_optional(&mut **tx)
            .await?;
        if found.is_none() {
            return Err(TermWriteError::MissingParent);
        }
        Ok(parent)
    }

    /// `wp_check_term_hierarchy_for_loops`: a loop stores parent 0.
    async fn acyclic_parent(
        &self,
        tx: &mut Tx<'_>,
        taxonomy: &str,
        id: i64,
        parent: i64,
    ) -> Result<i64, TermWriteError> {
        if parent <= 0 || parent == id {
            return Ok(0);
        }
        let tax = self.table_name("term_taxonomy");
        let sql = format!(
            "SELECT CAST(term_id AS SIGNED) AS id, CAST(parent AS SIGNED) AS parent \
             FROM {tax} WHERE taxonomy = ?"
        );
        let rows = sqlx::query(&sql)
            .bind(taxonomy)
            .fetch_all(&mut **tx)
            .await?;
        let mut parents = BTreeMap::new();
        for row in rows {
            parents.insert(
                row.try_get::<i64, _>("id")?,
                row.try_get::<i64, _>("parent")?,
            );
        }
        let mut cursor = parent;
        let mut seen = BTreeSet::from([id]);
        while cursor > 0 && seen.insert(cursor) {
            cursor = parents.get(&cursor).copied().unwrap_or(0);
        }
        Ok(if cursor > 0 { 0 } else { parent })
    }

    /// `Some(term_id)` when `wp_insert_term` would return `term_exists`.
    async fn insert_duplicate(
        &self,
        tx: &mut Tx<'_>,
        input: &NewTerm,
        parent: i64,
    ) -> Result<Option<i64>, TermWriteError> {
        let Some(name_id) = self
            .name_taken(tx, &input.taxonomy, &input.name, parent, 0)
            .await?
        else {
            return Ok(None);
        };
        if !input.slug_provided {
            return Ok(Some(name_id));
        }
        let name_slug = self.term_slug(tx, name_id).await?;
        if name_slug.as_deref() == Some(input.slug.as_str()) {
            return Ok(Some(name_id));
        }
        let sibling_only = (input.taxonomy == "category").then_some(parent);
        let taken = self
            .slug_owner(tx, &input.taxonomy, &input.slug, sibling_only)
            .await?;
        if input.taxonomy == "category" {
            Ok(taken)
        } else {
            Ok(taken.map(|_| name_id))
        }
    }

    async fn term_slug(&self, tx: &mut Tx<'_>, id: i64) -> Result<Option<String>, TermWriteError> {
        let terms = self.table_name("terms");
        let sql = format!("SELECT slug FROM {terms} WHERE term_id = ? LIMIT 1");
        Ok(sqlx::query_scalar(&sql)
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?)
    }

    /// Term that already uses `slug` in this taxonomy. `parent` limits the
    /// match to siblings, which is the hierarchical `term_exists` slug check.
    async fn slug_owner(
        &self,
        tx: &mut Tx<'_>,
        taxonomy: &str,
        slug: &str,
        parent: Option<i64>,
    ) -> Result<Option<i64>, TermWriteError> {
        if slug.is_empty() {
            return Ok(None);
        }
        let terms = self.table_name("terms");
        let tax = self.table_name("term_taxonomy");
        if let Some(parent) = parent {
            let sql = format!(
                "SELECT CAST(t.term_id AS SIGNED) FROM {terms} t \
                 INNER JOIN {tax} tt ON t.term_id = tt.term_id \
                 WHERE tt.taxonomy = ? AND t.slug = ? AND tt.parent = ? LIMIT 1"
            );
            return Ok(sqlx::query_scalar(&sql)
                .bind(taxonomy)
                .bind(slug)
                .bind(parent)
                .fetch_optional(&mut **tx)
                .await?);
        }
        let sql = format!(
            "SELECT CAST(t.term_id AS SIGNED) FROM {terms} t \
             INNER JOIN {tax} tt ON t.term_id = tt.term_id \
             WHERE tt.taxonomy = ? AND t.slug = ? LIMIT 1"
        );
        Ok(sqlx::query_scalar(&sql)
            .bind(taxonomy)
            .bind(slug)
            .fetch_optional(&mut **tx)
            .await?)
    }

    async fn name_taken(
        &self,
        tx: &mut Tx<'_>,
        taxonomy: &str,
        name: &str,
        parent: i64,
        except: i64,
    ) -> Result<Option<i64>, TermWriteError> {
        let terms = self.table_name("terms");
        let tax = self.table_name("term_taxonomy");
        let sql = format!(
            "SELECT CAST(t.term_id AS SIGNED) FROM {terms} t \
             INNER JOIN {tax} tt ON t.term_id = tt.term_id \
             WHERE tt.taxonomy = ? AND t.name = ? AND tt.parent = ? AND t.term_id != ? \
             LIMIT 1"
        );
        let id = sqlx::query_scalar(&sql)
            .bind(taxonomy)
            .bind(name)
            .bind(parent)
            .bind(except)
            .fetch_optional(&mut **tx)
            .await?;
        Ok(id)
    }

    async fn unique_slug(
        &self,
        tx: &mut Tx<'_>,
        taxonomy: &str,
        slug: &str,
        except: i64,
    ) -> Result<String, TermWriteError> {
        if slug.is_empty() {
            return Ok(String::new());
        }
        let terms = self.table_name("terms");
        let tax = self.table_name("term_taxonomy");
        let sql = format!(
            "SELECT t.slug FROM {terms} t \
             INNER JOIN {tax} tt ON t.term_id = tt.term_id \
             WHERE tt.taxonomy = ? AND t.term_id != ?"
        );
        let rows: Vec<String> = sqlx::query_scalar(&sql)
            .bind(taxonomy)
            .bind(except)
            .fetch_all(&mut **tx)
            .await?;
        let taken: BTreeSet<String> = rows.into_iter().collect();
        Ok(unique_term_slug(slug, |candidate| {
            taken.contains(candidate)
        }))
    }

    async fn default_category_id(&self, tx: &mut Tx<'_>) -> Result<i64, TermWriteError> {
        let options = self.table_name("options");
        let sql = format!(
            "SELECT option_value FROM {options} WHERE option_name = 'default_category' LIMIT 1"
        );
        let value: Option<String> = sqlx::query_scalar(&sql).fetch_optional(&mut **tx).await?;
        Ok(value
            .as_deref()
            .and_then(|raw| raw.trim().parse::<i64>().ok())
            .filter(|id| *id > 0)
            .unwrap_or(0))
    }

    async fn taxonomy_id(
        &self,
        tx: &mut Tx<'_>,
        taxonomy: &str,
        term_id: i64,
    ) -> Result<Option<i64>, TermWriteError> {
        let tax = self.table_name("term_taxonomy");
        let sql = format!(
            "SELECT CAST(term_taxonomy_id AS SIGNED) FROM {tax} \
             WHERE term_id = ? AND taxonomy = ? LIMIT 1"
        );
        Ok(sqlx::query_scalar(&sql)
            .bind(term_id)
            .bind(taxonomy)
            .fetch_optional(&mut **tx)
            .await?)
    }

    /// `wp_delete_term` without `force_default`: only an object whose sole term
    /// in this taxonomy is the one being deleted is attached to the default.
    /// Objects that still have another term keep that set.
    async fn reassign_objects(
        &self,
        tx: &mut Tx<'_>,
        taxonomy: &str,
        from_tt: i64,
        default_tt: i64,
    ) -> Result<(), TermWriteError> {
        if from_tt == default_tt {
            return Ok(());
        }
        let relationships = self.table_name("term_relationships");
        let tax = self.table_name("term_taxonomy");
        let objects: Vec<i64> = sqlx::query_scalar(&format!(
            "SELECT CAST(object_id AS SIGNED) FROM {relationships} WHERE term_taxonomy_id = ?"
        ))
        .bind(from_tt)
        .fetch_all(&mut **tx)
        .await?;
        for object_id in objects {
            let count: i64 = sqlx::query_scalar(&format!(
                "SELECT CAST(COUNT(*) AS SIGNED) FROM {relationships} tr \
                 INNER JOIN {tax} tt ON tr.term_taxonomy_id = tt.term_taxonomy_id \
                 WHERE tr.object_id = ? AND tt.taxonomy = ?"
            ))
            .bind(object_id)
            .bind(taxonomy)
            .fetch_one(&mut **tx)
            .await?;
            if count != 1 {
                continue;
            }
            let exists: Option<i64> = sqlx::query_scalar(&format!(
                "SELECT 1 FROM {relationships} \
                 WHERE object_id = ? AND term_taxonomy_id = ? LIMIT 1"
            ))
            .bind(object_id)
            .bind(default_tt)
            .fetch_optional(&mut **tx)
            .await?;
            if exists.is_none() {
                sqlx::query(&format!(
                    "INSERT INTO {relationships} (object_id, term_taxonomy_id, term_order) \
                     VALUES (?, ?, 0)"
                ))
                .bind(object_id)
                .bind(default_tt)
                .execute(&mut **tx)
                .await?;
            }
        }
        Ok(())
    }

    async fn recount(&self, tx: &mut Tx<'_>, tt_id: i64) -> Result<(), TermWriteError> {
        let relationships = self.table_name("term_relationships");
        let posts = self.table_name("posts");
        let taxonomy = self.table_name("term_taxonomy");
        let count: i64 = sqlx::query_scalar(&format!(
            "SELECT CAST(COUNT(*) AS SIGNED) FROM {relationships} tr \
             INNER JOIN {posts} p ON p.ID = tr.object_id \
             WHERE tr.term_taxonomy_id = ? AND p.post_status = 'publish' AND p.post_type = 'post'"
        ))
        .bind(tt_id)
        .fetch_one(&mut **tx)
        .await?;
        sqlx::query(&format!(
            "UPDATE {taxonomy} SET count = ? WHERE term_taxonomy_id = ?"
        ))
        .bind(count)
        .bind(tt_id)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

struct StoredTerm {
    tt_id: i64,
    name: String,
    slug: String,
    description: String,
    parent: i64,
}

fn insert_id(result: sqlx::mysql::MySqlQueryResult) -> Result<i64, TermWriteError> {
    i64::try_from(result.last_insert_id())
        .map_err(|err| TermWriteError::Database(Error::Message(err.to_string())))
}
