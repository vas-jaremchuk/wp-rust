import { useEffect, useMemo, useState } from "react";
import {
  CreateButton,
  Datagrid,
  FunctionField,
  List,
  TopToolbar,
  useCreatePath,
  useDataProvider,
  useGetMany,
  useListContext,
  useNotify,
  useRefresh,
  useUnselectAll,
  type Identifier,
  type RaRecord,
} from "react-admin";
import { Link } from "react-router-dom";
import { readSession } from "../api";
import { contentLabel } from "../writeBody";
import { useCollectedList } from "./collect";
import {
  ACTION_LABEL,
  POST_TABS,
  canCreatePosts,
  canDeletePost,
  canEditPost,
  dateStatusText,
  defaultPostListFilter,
  postListQuery,
  visibleBulkActions,
  type BulkAction,
  type Caps,
  type PostRef,
  type TermRef,
} from "./model";
import { PostFilterBar, PostStatusTabs } from "./widgets";

export function PostList() {
  return (
    <List
      resource="posts"
      actions={<PostListActions />}
      filterDefaultValues={defaultPostListFilter}
      sort={{ field: "date", order: "DESC" }}
      perPage={20}
      exporter={false}
    >
      <PostListView />
    </List>
  );
}

function PostListActions() {
  const caps = sessionCaps();
  return <TopToolbar>{canCreatePosts(caps) ? <CreateButton /> : null}</TopToolbar>;
}

function PostListView() {
  const { filterValues, setFilters, data, total, isPending } = useListContext();
  const status = typeof filterValues.status === "string" ? filterValues.status : "any";
  const search = typeof filterValues.search === "string" ? filterValues.search : "";
  const categoryId = readCategory(filterValues.categories);
  const categories = useCollectedList("categories", "name");
  const reload = `${total ?? 0}:${(data ?? []).map((row) => String(row.id)).join(",")}`;
  const counts = useStatusCounts(reload);
  const terms: TermRef[] = categories.rows.map((row) => ({
    id: Number(row.id),
    name: typeof row.name === "string" ? row.name : "",
    parent: typeof row.parent === "number" ? row.parent : 0,
  }));

  const apply = (next: { status?: string; search?: string; categoryId?: number | null }) => {
    const request = postListQuery({
      status: next.status ?? status,
      search: next.search ?? search,
      categoryId: next.categoryId === undefined ? categoryId : next.categoryId,
      page: 1,
      perPage: 20,
    });
    setFilters(request.filter, request.filter);
  };

  return (
    <div className="post-list">
      <PostStatusTabs current={status} counts={counts} onSelect={(next) => apply({ status: next })} />
      <PostFilterBar
        search={search}
        categoryId={categoryId}
        categories={terms}
        onSearch={(next) => apply({ search: next })}
        onCategory={(next) => apply({ categoryId: next })}
      />
      {categories.error ? <p className="login-error">{categories.error}</p> : null}
      {isPending ? <p>Loading…</p> : null}
      <PostTable tab={status} />
    </div>
  );
}

function PostTable({ tab }: { tab: string }) {
  const { data } = useListContext();
  const rows = data ?? [];
  const authorKey = rows.map((row) => (typeof row.author === "number" ? row.author : "")).join(",");
  const categoryKey = rows.map((row) => (Array.isArray(row.categories) ? row.categories.join(".") : "")).join(",");
  const tagKey = rows.map((row) => (Array.isArray(row.tags) ? row.tags.join(".") : "")).join(",");
  const authorIds = useMemo(() => idsFromKey(authorKey), [authorKey]);
  const categoryIds = useMemo(() => idsFromKey(categoryKey), [categoryKey]);
  const tagIds = useMemo(() => idsFromKey(tagKey), [tagKey]);
  const { data: authors } = useGetMany("users", { ids: authorIds });
  const { data: categories } = useGetMany("categories", { ids: categoryIds });
  const { data: tags } = useGetMany("tags", { ids: tagIds });
  const authorName = nameMap(authors);
  const categoryName = nameMap(categories);
  const tagName = nameMap(tags);
  return (
    <Datagrid bulkActionButtons={<PostBulkActions tab={tab} />} rowClick={false}>
        <FunctionField
          label="Title"
          sortBy="title"
          render={(record: RaRecord) => <TitleCell record={record} />}
        />
        <FunctionField
          label="Author"
          render={(record: RaRecord) => {
            const id = typeof record.author === "number" ? record.author : 0;
            if (!id) {
              return null;
            }
            return authorName.get(id) ?? `User ${id}`;
          }}
        />
        <FunctionField
          label="Categories"
          render={(record: RaRecord) => termNames(record.categories, categoryName)}
        />
        <FunctionField label="Tags" render={(record: RaRecord) => termNames(record.tags, tagName)} />
        <FunctionField
          label="Date"
          sortBy="date"
          render={(record: RaRecord) =>
            dateStatusText(
              typeof record.status === "string" ? record.status : "",
              typeof record.date === "string" ? record.date : "",
            )
          }
        />
    </Datagrid>
  );
}

function TitleCell({ record }: { record?: RaRecord }) {
  const createPath = useCreatePath();
  const notify = useNotify();
  const refresh = useRefresh();
  const dataProvider = useDataProvider();
  const caps = sessionCaps();
  const userId = readSession()?.user.id ?? 0;
  if (!record) {
    return null;
  }
  const author = typeof record.author === "number" ? record.author : 0;
  const status = typeof record.status === "string" ? record.status : "";
  const editable = canEditPost(caps, userId, author, status);
  const removable = canDeletePost(caps, userId, author, status);
  const label = contentLabel(record);
  const run = (action: BulkAction) => {
    if (action !== "restore") {
      const question =
        action === "delete"
          ? "Delete this post permanently? This cannot be undone."
          : "Move this post to the Trash?";
      if (typeof window !== "undefined" && !window.confirm(question)) {
        return;
      }
    }
    const task =
      action === "restore"
        ? dataProvider.update("posts", { id: record.id, data: { status: "draft" }, previousData: record })
        : dataProvider.delete("posts", {
            id: record.id,
            previousData: record,
            meta: { force: action === "delete" },
          });
    task.then(
      () => {
        notify(action === "restore" ? "Restored" : action === "delete" ? "Deleted" : "Moved to the Trash", {
          type: "info",
        });
        refresh();
      },
      (error: unknown) => {
        notify(error instanceof Error ? error.message : "Could not update the post.", { type: "error" });
      },
    );
  };
  return (
    <span className="post-title-cell">
      {editable && status !== "trash" ? (
        <Link to={createPath({ resource: "posts", type: "edit", id: record.id })}>{label}</Link>
      ) : (
        label
      )}
      <span className="row-actions">
        {status !== "trash" && removable ? (
          <button type="button" onClick={() => run("trash")}>
            Trash
          </button>
        ) : null}
        {status === "trash" && editable ? (
          <button type="button" onClick={() => run("restore")}>
            Restore
          </button>
        ) : null}
        {status === "trash" && removable ? (
          <button type="button" onClick={() => run("delete")}>
            Delete permanently
          </button>
        ) : null}
      </span>
    </span>
  );
}

function nameMap(rows: RaRecord[] | undefined): Map<number, string> {
  const names = new Map<number, string>();
  for (const row of rows ?? []) {
    if (typeof row.name === "string" && row.name !== "") {
      names.set(Number(row.id), row.name);
    }
  }
  return names;
}

function termNames(value: unknown, names: Map<number, string>): string {
  if (!Array.isArray(value)) {
    return "—";
  }
  const ids = value.filter((id): id is number => typeof id === "number");
  if (ids.length === 0) {
    return "—";
  }
  return ids.map((id) => names.get(id) ?? String(id)).join(", ");
}

function idsFromKey(key: string): number[] {
  const ids = new Set<number>();
  for (const part of key.split(/[^0-9]+/)) {
    if (part === "") {
      continue;
    }
    const id = Number(part);
    if (id > 0) {
      ids.add(id);
    }
  }
  return [...ids];
}

function PostBulkActions({ tab }: { tab: string }) {
  const { selectedIds, data } = useListContext();
  const resource = "posts";
  const dataProvider = useDataProvider();
  const notify = useNotify();
  const refresh = useRefresh();
  const unselectAll = useUnselectAll(resource);
  const [pending, setPending] = useState(false);
  const caps = sessionCaps();
  const userId = readSession()?.user.id ?? 0;
  const selected = selectedPosts(selectedIds, data);
  const actions = visibleBulkActions(tab, selected, caps, userId);
  if (actions.length === 0) {
    return null;
  }
  const run = (action: BulkAction) => {
    const question =
      action === "delete"
        ? "Delete the selected posts permanently? This cannot be undone."
        : action === "trash"
          ? "Move the selected posts to the Trash?"
          : "Restore the selected posts?";
    if (typeof window !== "undefined" && !window.confirm(question)) {
      return;
    }
    setPending(true);
    Promise.all(
      selected.map((post) => {
        const previous = (data ?? []).find((row) => String(row.id) === String(post.id)) ?? { id: post.id };
        if (action === "restore") {
          return dataProvider.update("posts", {
            id: post.id,
            data: { status: "draft" },
            previousData: previous,
          });
        }
        return dataProvider.delete("posts", {
          id: post.id,
          previousData: previous,
          meta: { force: action === "delete" },
        });
      }),
    )
      .then(() => {
        unselectAll();
        refresh();
        notify(
          action === "restore" ? "Restored" : action === "delete" ? "Deleted" : "Moved to the Trash",
          { type: "info" },
        );
      })
      .catch((error: unknown) => {
        notify(error instanceof Error ? error.message : "Could not update the posts.", { type: "error" });
        refresh();
      })
      .finally(() => setPending(false));
  };
  return (
    <>
      {actions.map((action) => (
        <button key={action} type="button" disabled={pending} onClick={() => run(action)}>
          {ACTION_LABEL[action]}
        </button>
      ))}
    </>
  );
}

function useStatusCounts(reload: string): Partial<Record<string, number>> {
  const dataProvider = useDataProvider();
  const [counts, setCounts] = useState<Partial<Record<string, number>>>({});
  useEffect(() => {
    let cancelled = false;
    Promise.all(
      POST_TABS.map(async (tab) => {
        try {
          const result = await dataProvider.getList(
            "posts",
            postListQuery({
              status: tab.id,
              search: "",
              categoryId: null,
              page: 1,
              perPage: 1,
            }),
          );
          return [tab.id, result.total ?? 0] as const;
        } catch {
          return [tab.id, undefined] as const;
        }
      }),
    ).then((pairs) => {
      if (cancelled) {
        return;
      }
      const next: Partial<Record<string, number>> = {};
      for (const [id, total] of pairs) {
        if (typeof total === "number") {
          next[id] = total;
        }
      }
      setCounts(next);
    });
    return () => {
      cancelled = true;
    };
  }, [dataProvider, reload]);
  return counts;
}

function sessionCaps(): Caps {
  return readSession()?.user.capabilities ?? {};
}

function readCategory(value: unknown): number | null {
  if (typeof value === "number" && value > 0) {
    return value;
  }
  if (typeof value === "string" && /^\d+$/.test(value)) {
    return Number(value);
  }
  if (Array.isArray(value)) {
    const first = value[0];
    if (typeof first === "number" && first > 0) {
      return first;
    }
  }
  return null;
}

function selectedPosts(ids: Identifier[], data: RaRecord[] | undefined): PostRef[] {
  const byId = new Map((data ?? []).map((row) => [String(row.id), row]));
  return ids.map((id) => {
    const row = byId.get(String(id));
    return {
      id: Number(id),
      author: row && typeof row.author === "number" ? row.author : 0,
      status: row && typeof row.status === "string" ? row.status : "",
    };
  });
}
