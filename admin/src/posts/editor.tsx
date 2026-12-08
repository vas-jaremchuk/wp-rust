import { useEffect, useRef, useState } from "react";
import {
  Create,
  Edit,
  useCreate,
  useDataProvider,
  useDelete,
  useGetMany,
  useGetOne,
  useNotify,
  useRecordContext,
  useRedirect,
  useRefresh,
  useUpdate,
  type RaRecord,
} from "react-admin";
import { fetchSite, readSession } from "../api";
import { apiBase } from "../config";
import { contentLabel, rawText } from "../writeBody";
import { useCollectedList } from "./collect";
import {
  canStick,
  editorButtons,
  editorSavePayload,
  emptyForm,
  formFromRecord,
  offsetSecondsAt,
  parentCreatesCycle,
  publishLabel,
  statusChoices,
  type Caps,
  type ContentKind,
  type EditorButton,
  type EditorSnapshot,
  type PageNode,
  type SaveAction,
  type TermRef,
} from "./model";
import { CategoryTree, HtmlEditor, MediaChoices, PageParentSelect, PostEditorActions, TagTokens } from "./widgets";

const EMPTY_IDS: number[] = [];

/** Saves that write `parent`. Trash, restore, and delete do not. */
const PARENT_SAVE: readonly EditorButton[] = ["draft", "publish", "update", "pending"];

export function PostEdit() {
  return (
    <Edit mutationMode="pessimistic" redirect={false}>
      <PostEditor creating={false} kind="posts" />
    </Edit>
  );
}

export function PostCreate() {
  return (
    <Create redirect="list">
      <PostEditor creating kind="posts" />
    </Create>
  );
}

export function PageEdit() {
  return (
    <Edit mutationMode="pessimistic" redirect={false}>
      <PostEditor creating={false} kind="pages" />
    </Edit>
  );
}

export function PageCreate() {
  return (
    <Create redirect="list">
      <PostEditor creating kind="pages" />
    </Create>
  );
}

const PAGE_PARENT_FILTER = { status: "any", context: "view" };

function PostEditor({ creating, kind }: { creating: boolean; kind: ContentKind }) {
  const record = useRecordContext();
  const recordRef = useRef(record);
  recordRef.current = record;
  const session = readSession();
  const caps: Caps = session?.user.capabilities ?? {};
  const userId = session?.user.id ?? 0;
  const [offset, setOffset] = useState(0);
  const [clockReady, setClockReady] = useState(false);
  const [form, setForm] = useState<EditorSnapshot | null>(null);
  const baselineDate = useRef("");
  const [pending, setPending] = useState(false);
  const [tagNames, setTagNames] = useState<Record<number, string>>({});
  const [mediaOpen, setMediaOpen] = useState(false);
  const notify = useNotify();
  const redirect = useRedirect();
  const refresh = useRefresh();
  const dataProvider = useDataProvider();
  const [update] = useUpdate();
  const [create] = useCreate();
  const [remove] = useDelete();
  const pages = kind === "pages";
  const categories = useCollectedList("categories", "name", "ASC", {}, !pages);
  const pageCatalog = useCollectedList("pages", "menu_order", "ASC", PAGE_PARENT_FILTER, pages);
  const mediaCollected = useCollectedList("media", "date", "DESC");

  useEffect(() => {
    let cancelled = false;
    fetchSite(apiBase).then(
      (site) => {
        if (cancelled) {
          return;
        }
        setOffset(offsetSecondsAt(site.gmtOffset));
        setClockReady(true);
      },
      () => {
        if (!cancelled) {
          setClockReady(true);
        }
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);

  const recordKey =
    record && typeof record.id !== "undefined"
      ? `${String(record.id)}:${typeof record.modified === "string" ? record.modified : ""}`
      : "new";

  useEffect(() => {
    if (!clockReady) {
      return;
    }
    const now = Date.now();
    const next = creating
      ? emptyForm(now, offset)
      : recordRef.current
        ? formFromRecord(recordRef.current, now, offset)
        : null;
    if (!next) {
      return;
    }
    baselineDate.current = next.date.slice(0, 16);
    setForm(next);
  }, [clockReady, creating, recordKey, offset]);

  const tagIds = form?.tags.length ? form.tags : EMPTY_IDS;
  const { data: tagRows } = useGetMany("tags", { ids: tagIds });
  const featuredId = form?.featuredMedia ?? 0;
  const { data: featured } = useGetOne(
    "media",
    { id: featuredId > 0 ? featuredId : 0 },
    { enabled: featuredId > 0 },
  );

  if (!form) {
    return <p>Loading…</p>;
  }

  const author =
    !creating && record && typeof record.author === "number" ? record.author : userId;
  const pageId = !creating && record && typeof record.id === "number" ? record.id : null;
  const pageNodes = pageNodesFrom(pageCatalog.rows);
  // Hold saves until the parent tree has loaded. A failed load still allows a save:
  // the notice shows the error, and the stored parent is left unchanged.
  const parentsLoaded = !pages || pageCatalog.ready;
  const parentsKnown = parentsLoaded && pageCatalog.error === null;
  const ancestorError =
    parentsKnown && pageId !== null && parentCreatesCycle(pageNodes, pageId, form.parent);
  const buttons = editorButtons({
    creating,
    status: form.status,
    caps,
    userId,
    author,
    kind,
  });
  const terms = categories.rows.map(termRef);
  const tags = form.tags.map((id) => ({
    id,
    name: tagNames[id] ?? tagName(tagRows, id),
  }));
  const media = mediaItems(mediaCollected.rows, featured);

  const onAction = (button: EditorButton) => {
    if (!parentsLoaded && PARENT_SAVE.includes(button)) {
      return;
    }
    if (PARENT_SAVE.includes(button) && ancestorError) {
      notify("A page cannot be its own ancestor.", { type: "error" });
      return;
    }
    if (button === "trash" || button === "delete") {
      const force = button === "delete";
      const item = pages ? "page" : "post";
      const label = force ? `Delete this ${item} permanently?` : `Move this ${item} to the Trash?`;
      if (typeof window !== "undefined" && !window.confirm(label)) {
        return;
      }
      if (!record || record.id === undefined) {
        return;
      }
      setPending(true);
      remove(
        kind,
        { id: record.id, previousData: record, meta: { force } },
        {
          onSuccess: () => {
            notify(force ? "Deleted" : "Moved to the Trash", { type: "info" });
            redirect("list", kind);
          },
          onError: (error: unknown) => {
            notify(error instanceof Error ? error.message : "Could not delete.", { type: "error" });
            setPending(false);
          },
        },
      );
      return;
    }
    const payload = editorSavePayload(button, form, caps, Date.now(), offset, kind);
    setPending(true);
    if (creating) {
      create(
        kind,
        { data: payload },
        {
          onSuccess: () => {
            notify(savedMessage(kind, button, payload), { type: "info" });
            redirect("list", kind);
          },
          onError: (error: unknown) => {
            notify(error instanceof Error ? error.message : "Could not save.", { type: "error" });
            setPending(false);
          },
        },
      );
      return;
    }
    if (!record || record.id === undefined) {
      setPending(false);
      return;
    }
    update(
      kind,
      { id: record.id, data: payload, previousData: record },
      {
        onSuccess: () => {
          notify(savedMessage(kind, button, payload), { type: "info" });
          setPending(false);
          refresh();
        },
        onError: (error: unknown) => {
          notify(error instanceof Error ? error.message : "Could not save.", { type: "error" });
          setPending(false);
        },
      },
    );
  };

  const addTag = (name: string) => {
    const known = tags.find((tag) => tag.name.toLowerCase() === name.toLowerCase());
    if (known) {
      return;
    }
    setPending(true);
    dataProvider
      .getList("tags", {
        pagination: { page: 1, perPage: 100 },
        sort: { field: "name", order: "ASC" },
        filter: { search: name },
      })
      .then(async (found) => {
        const match = found.data.find(
          (row) => String(row.name).toLowerCase() === name.toLowerCase(),
        );
        if (match) {
          rememberTag(Number(match.id), String(match.name));
          return;
        }
        const created = await dataProvider.create("tags", { data: { name } });
        rememberTag(Number(created.data.id), rawText(created.data.name) || name);
      })
      .catch((error: unknown) => {
        notify(error instanceof Error ? error.message : "Could not add that tag.", { type: "error" });
      })
      .finally(() => setPending(false));
  };

  const rememberTag = (id: number, name: string) => {
    if (!Number.isFinite(id)) {
      return;
    }
    setTagNames((current) => ({ ...current, [id]: name }));
    setForm((current) =>
      current && !current.tags.includes(id) ? { ...current, tags: [...current.tags, id] } : current,
    );
  };

  return (
    <div className="post-editor">
      <div className="post-main">
        <label>
          Title
          <input
            value={form.title}
            onChange={(event) => setForm({ ...form, title: event.target.value })}
          />
        </label>
        <label>
          Slug
          <input
            value={form.slug}
            onChange={(event) => setForm({ ...form, slug: event.target.value })}
          />
        </label>
        <HtmlEditor
          revision={creating ? "new" : recordKey}
          value={form.contentDirty ? form.content : form.originalContent}
          onChange={(html, dirty) => {
            if (!dirty) {
              return;
            }
            setForm((current) => {
              if (!current) {
                return current;
              }
              // Keep the stored HTML when the field reports the same string.
              if (html === current.originalContent) {
                return { ...current, content: current.originalContent, contentDirty: false };
              }
              return { ...current, content: html, contentDirty: true };
            });
          }}
        />
        <label>
          Excerpt
          <textarea
            value={form.excerpt}
            onChange={(event) => setForm({ ...form, excerpt: event.target.value })}
          />
        </label>
      </div>
      <aside className="post-side">
        <section>
          <h2>Publish</h2>
          <label>
            Status
            <select
              value={form.status}
              disabled={form.status === "trash"}
              onChange={(event) => setForm({ ...form, status: event.target.value })}
            >
              {statusChoices(caps, form.status, kind).map((choice) => (
                <option key={choice.value} value={choice.value}>
                  {choice.label}
                </option>
              ))}
            </select>
          </label>
          <label>
            Publish date
            <input
              type="datetime-local"
              value={form.date.slice(0, 16)}
              onChange={(event) => {
                const next = event.target.value;
                setForm((current) => {
                  if (!current) {
                    return current;
                  }
                  return {
                    ...current,
                    date: next,
                    dateDirty: next !== baselineDate.current,
                  };
                });
              }}
            />
          </label>
          {canStick(caps, kind) ? (
            <label className="post-check">
              <input
                type="checkbox"
                checked={form.sticky && form.status !== "private" && form.password === ""}
                disabled={form.status === "private" || form.password !== ""}
                onChange={(event) => setForm({ ...form, sticky: event.target.checked })}
              />
              Stick to the top of the blog
            </label>
          ) : null}
          {!pages && form.password ? (
            <p className="post-muted">This post has a password, so it cannot be sticky.</p>
          ) : null}
          {!pages && categories.error ? <p className="login-error">{categories.error}</p> : null}
          <PostEditorActions
            buttons={buttons}
            publishLabel={publishLabel(form.status, form.date, form.dateDirty, Date.now(), offset)}
            pending={pending}
            disabledButtons={parentsLoaded ? undefined : PARENT_SAVE}
            onAction={onAction}
          />
        </section>
        {pages ? (
          <section>
            <h2>Page attributes</h2>
            {pageCatalog.error ? <p className="login-error">{pageCatalog.error}</p> : null}
            {parentsKnown ? (
              <PageParentSelect
                pages={pageNodes}
                pageId={pageId}
                parentId={form.parent}
                onChange={(parent) => setForm((current) => (current ? { ...current, parent } : current))}
              />
            ) : pageCatalog.error ? null : (
              <p className="post-muted">Loading pages…</p>
            )}
            <label>
              Order
              <input
                type="number"
                value={form.menuOrder}
                onChange={(event) => {
                  const parsed = Number(event.target.value);
                  setForm((current) =>
                    current
                      ? { ...current, menuOrder: Number.isFinite(parsed) ? Math.trunc(parsed) : 0 }
                      : current,
                  );
                }}
              />
            </label>
          </section>
        ) : (
        <>
        <section>
          <h2>Categories</h2>
          <CategoryTree
            terms={terms}
            selected={form.categories}
            onToggle={(id) =>
              setForm((current) => {
                if (!current) {
                  return current;
                }
                const selected = current.categories.includes(id)
                  ? current.categories.filter((item) => item !== id)
                  : [...current.categories, id];
                return { ...current, categories: selected };
              })
            }
          />
        </section>
        <section>
          <h2>Tags</h2>
          <TagTokens
            tags={tags}
            onRemove={(id) =>
              setForm((current) =>
                current ? { ...current, tags: current.tags.filter((item) => item !== id) } : current,
              )
            }
            onAdd={addTag}
          />
        </section>
        </>
        )}
        <section>
          <h2>Featured image</h2>
          {mediaCollected.error ? <p className="login-error">{mediaCollected.error}</p> : null}
          <button type="button" onClick={() => setMediaOpen((open) => !open)}>
            {mediaOpen ? "Close media" : "Choose from media"}
          </button>
          {mediaOpen ? (
            <MediaChoices
              items={media}
              selected={form.featuredMedia}
              onSelect={(id) => {
                setForm((current) => (current ? { ...current, featuredMedia: id } : current));
                setMediaOpen(false);
              }}
              onClear={() => setForm((current) => (current ? { ...current, featuredMedia: 0 } : current))}
            />
          ) : form.featuredMedia > 0 ? (
            <p>{media.find((item) => item.id === form.featuredMedia)?.title ?? `Media ${form.featuredMedia}`}</p>
          ) : (
            <p className="post-muted">No featured image.</p>
          )}
        </section>
      </aside>
    </div>
  );
}

function savedMessage(kind: ContentKind, action: SaveAction, payload: Record<string, unknown>): string {
  if (action === "draft") {
    return "Draft saved";
  }
  if (action === "pending") {
    return "Submitted for review";
  }
  if (action === "restore") {
    return "Restored";
  }
  if (payload.status === "future") {
    return "Scheduled";
  }
  if (action === "publish") {
    return "Published";
  }
  return kind === "pages" ? "Page updated" : "Post updated";
}

function pageNodesFrom(rows: RaRecord[]): PageNode[] {
  return rows.map((row) => ({
    id: Number(row.id),
    title: contentLabel(row),
    parent: typeof row.parent === "number" ? row.parent : 0,
    menuOrder: typeof row.menu_order === "number" ? row.menu_order : 0,
  }));
}

function termRef(row: RaRecord): TermRef {
  return {
    id: Number(row.id),
    name: typeof row.name === "string" ? row.name : `Category ${row.id}`,
    parent: typeof row.parent === "number" ? row.parent : 0,
  };
}

function tagName(rows: RaRecord[] | undefined, id: number): string {
  const match = rows?.find((row) => Number(row.id) === id);
  if (match && typeof match.name === "string" && match.name !== "") {
    return match.name;
  }
  return `Tag ${id}`;
}

function mediaItems(
  rows: RaRecord[] | undefined,
  featured: RaRecord | undefined,
): { id: number; title: string; sourceUrl: string }[] {
  const items = (rows ?? []).map(mediaItem);
  if (featured && !items.some((item) => item.id === Number(featured.id))) {
    items.unshift(mediaItem(featured));
  }
  return items;
}

function mediaItem(row: RaRecord): { id: number; title: string; sourceUrl: string } {
  const source = row.source_url;
  return {
    id: Number(row.id),
    title: rawText(row.title) || `Media ${row.id}`,
    sourceUrl: typeof source === "string" ? source : "",
  };
}
