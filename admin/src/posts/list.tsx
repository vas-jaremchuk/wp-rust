import { useEffect, useMemo, useState, type ReactNode } from "react";
import {
  CreateButton,
  Datagrid,
  FunctionField,
  List,
  ListContextProvider,
  Pagination,
  TopToolbar,
  useCreatePath,
  useDataProvider,
  useGetMany,
  useListContext,
  useNotify,
  useRefresh,
  useUnselectAll,
  type Identifier,
  type ListControllerResult,
  type RaRecord,
} from "react-admin";
import { Link } from "react-router-dom";
import { readSession } from "../api";
import { contentLabel } from "../writeBody";
import { useCollectedList } from "./collect";
import {
  ACTION_LABEL,
  PAGE_LIST_PER_PAGE,
  POST_TABS,
  canCreate,
  canDeletePost,
  canEditPost,
  dateStatusText,
  defaultPageListFilter,
  defaultPostListFilter,
  pageListQuery,
  pageTree,
  postListQuery,
  visibleBulkActions,
  type BulkAction,
  type Caps,
  type ContentKind,
  type PageNode,
  type PostRef,
  type TermRef,
} from "./model";
import { PageTitleText, PostFilterBar, PostStatusTabs } from "./widgets";

const POST_PER_PAGE = 20;

/** One choice, so the rows control cannot shrink the hierarchy below the REST page. */
const pagePagination = <Pagination rowsPerPageOptions={[PAGE_LIST_PER_PAGE]} />;

export function PostList() {
  return <ResourceList kind="posts" />;
}

export function PageList() {
  return <ResourceList kind="pages" />;
}

function ResourceList({ kind }: { kind: ContentKind }) {
  const pages = kind === "pages";
  return (
    <List
      resource={kind}
      actions={<ListActions kind={kind} />}
      filterDefaultValues={pages ? defaultPageListFilter : defaultPostListFilter}
      sort={pages ? { field: "menu_order", order: "ASC" } : { field: "date", order: "DESC" }}
      perPage={pages ? PAGE_LIST_PER_PAGE : POST_PER_PAGE}
      pagination={pages ? pagePagination : undefined}
      exporter={false}
    >
      <ResourceListView kind={kind} />
    </List>
  );
}

function ListActions({ kind }: { kind: ContentKind }) {
  const caps = sessionCaps();
  return <TopToolbar>{canCreate(caps, kind) ? <CreateButton /> : null}</TopToolbar>;
}

function ResourceListView({ kind }: { kind: ContentKind }) {
  const { filterValues, setFilters, data, total, isPending } = useListContext();
  const pages = kind === "pages";
  const status = typeof filterValues.status === "string" ? filterValues.status : "any";
  const search = typeof filterValues.search === "string" ? filterValues.search : "";
  const categoryId = readCategory(filterValues.categories);
  const categories = useCollectedList("categories", "name", "ASC", {}, !pages);
  const reload = `${total ?? 0}:${(data ?? []).map((row) => String(row.id)).join(",")}`;
  const counts = useStatusCounts(kind, reload);
  const terms: TermRef[] = categories.rows.map((row) => ({
    id: Number(row.id),
    name: typeof row.name === "string" ? row.name : "",
    parent: typeof row.parent === "number" ? row.parent : 0,
  }));

  const apply = (next: { status?: string; search?: string; categoryId?: number | null }) => {
    const request = pages
      ? pageListQuery({
          status: next.status ?? status,
          search: next.search ?? search,
          page: 1,
          perPage: PAGE_LIST_PER_PAGE,
        })
      : postListQuery({
          status: next.status ?? status,
          search: next.search ?? search,
          categoryId: next.categoryId === undefined ? categoryId : next.categoryId,
          page: 1,
          perPage: POST_PER_PAGE,
        });
    setFilters(request.filter, request.filter);
  };

  return (
    <div className="post-list">
      <PostStatusTabs current={status} counts={counts} onSelect={(next) => apply({ status: next })} />
      <PostFilterBar
        search={search}
        searchLabel={pages ? "Search pages" : "Search posts"}
        categoryId={pages ? undefined : categoryId}
        categories={pages ? undefined : terms}
        onSearch={(next) => apply({ search: next })}
        onCategory={pages ? undefined : (next) => apply({ categoryId: next })}
      />
      {!pages && categories.error ? <p className="login-error">{categories.error}</p> : null}
      {isPending ? <p>Loading…</p> : null}
      <ResourceTable kind={kind} tab={status} />
    </div>
  );
}

function ResourceTable({ kind, tab }: { kind: ContentKind; tab: string }) {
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
  const table = (
    <Datagrid bulkActionButtons={<BulkActions kind={kind} tab={tab} />} rowClick={false}>
        <FunctionField
          label="Title"
          sortBy={kind === "pages" ? undefined : "title"}
          sortable={kind !== "pages"}
          render={(record: RaRecord) => (
            <TitleCell kind={kind} record={record} depth={typeof record.depth === "number" ? record.depth : 0} />
          )}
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
        {kind === "posts" ? (
          <FunctionField
            label="Categories"
            render={(record: RaRecord) => termNames(record.categories, categoryName)}
          />
        ) : null}
        {kind === "posts" ? (
          <FunctionField label="Tags" render={(record: RaRecord) => termNames(record.tags, tagName)} />
        ) : null}
        <FunctionField
          label="Date"
          sortBy={kind === "pages" ? undefined : "date"}
          sortable={kind !== "pages"}
          render={(record: RaRecord) =>
            dateStatusText(
              typeof record.status === "string" ? record.status : "",
              typeof record.date === "string" ? record.date : "",
            )
          }
        />
    </Datagrid>
  );
  if (kind !== "pages") {
    return table;
  }
  return <HierarchicalPages>{table}</HierarchicalPages>;
}

function HierarchicalPages({ children }: { children: ReactNode }) {
  const list = useListContext();
  const ordered = hierarchicalRecords(list.data);
  return (
    <ListContextProvider value={{ ...list, data: ordered } as ListControllerResult}>
      {children}
    </ListContextProvider>
  );
}

function hierarchicalRecords(rows: RaRecord[] | undefined): RaRecord[] {
  const records = rows ?? [];
  const nodes: PageNode[] = records.map((row) => ({
    id: Number(row.id),
    title: contentLabel(row),
    parent: typeof row.parent === "number" ? row.parent : 0,
    menuOrder: typeof row.menu_order === "number" ? row.menu_order : 0,
  }));
  const byId = new Map(records.map((row) => [Number(row.id), row]));
  return pageTree(nodes).flatMap((node) => {
    const record = byId.get(node.id);
    return record ? [{ ...record, depth: node.depth }] : [];
  });
}

function TitleCell({ kind, record, depth }: { kind: ContentKind; record?: RaRecord; depth: number }) {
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
  const editable = canEditPost(caps, userId, author, status, kind);
  const removable = canDeletePost(caps, userId, author, status, kind);
  const label = contentLabel(record);
  const item = kind === "pages" ? "page" : "post";
  const run = (action: BulkAction) => {
    if (action !== "restore") {
      const question =
        action === "delete"
          ? `Delete this ${item} permanently? This cannot be undone.`
          : `Move this ${item} to the Trash?`;
      if (typeof window !== "undefined" && !window.confirm(question)) {
        return;
      }
    }
    const task =
      action === "restore"
        ? dataProvider.update(kind, { id: record.id, data: { status: "draft" }, previousData: record })
        : dataProvider.delete(kind, {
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
        notify(error instanceof Error ? error.message : `Could not update the ${item}.`, { type: "error" });
      },
    );
  };
  const title = kind === "pages" ? <PageTitleText depth={depth} title={label} /> : label;
  return (
    <span className="post-title-cell">
      {editable && status !== "trash" ? (
        <Link to={createPath({ resource: kind, type: "edit", id: record.id })}>{title}</Link>
      ) : (
        title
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

function BulkActions({ kind, tab }: { kind: ContentKind; tab: string }) {
  const { selectedIds, data } = useListContext();
  const resource = kind;
  const item = kind === "pages" ? "pages" : "posts";
  const dataProvider = useDataProvider();
  const notify = useNotify();
  const refresh = useRefresh();
  const unselectAll = useUnselectAll(resource);
  const [pending, setPending] = useState(false);
  const caps = sessionCaps();
  const userId = readSession()?.user.id ?? 0;
  const selected = selectedPosts(selectedIds, data);
  const actions = visibleBulkActions(tab, selected, caps, userId, kind);
  if (actions.length === 0) {
    return null;
  }
  const run = (action: BulkAction) => {
    const question =
      action === "delete"
        ? `Delete the selected ${item} permanently? This cannot be undone.`
        : action === "trash"
          ? `Move the selected ${item} to the Trash?`
          : `Restore the selected ${item}?`;
    if (typeof window !== "undefined" && !window.confirm(question)) {
      return;
    }
    setPending(true);
    Promise.all(
      selected.map((post) => {
        const previous = (data ?? []).find((row) => String(row.id) === String(post.id)) ?? { id: post.id };
        if (action === "restore") {
          return dataProvider.update(resource, {
            id: post.id,
            data: { status: "draft" },
            previousData: previous,
          });
        }
        return dataProvider.delete(resource, {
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
        notify(error instanceof Error ? error.message : `Could not update the ${item}.`, { type: "error" });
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

function useStatusCounts(kind: ContentKind, reload: string): Partial<Record<string, number>> {
  const dataProvider = useDataProvider();
  const [counts, setCounts] = useState<Partial<Record<string, number>>>({});
  useEffect(() => {
    let cancelled = false;
    Promise.all(
      POST_TABS.map(async (tab) => {
        try {
          const result = await dataProvider.getList(
            kind,
            kind === "pages"
              ? pageListQuery({ status: tab.id, search: "", page: 1, perPage: 1 })
              : postListQuery({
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
  }, [dataProvider, kind, reload]);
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
