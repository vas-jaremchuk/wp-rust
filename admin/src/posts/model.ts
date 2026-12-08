import { rawText } from "../writeBody";

/** Caps the posts and pages screens consult. A missing or false entry is denied. */
export type Caps = Record<string, boolean>;

/** Built-in type these screens edit. Pages use the `*_pages` primitive caps. */
export type ContentKind = "posts" | "pages";

export type SaveAction = "draft" | "publish" | "update" | "pending" | "restore";

export type EditorButton =
  | "draft"
  | "publish"
  | "update"
  | "pending"
  | "trash"
  | "restore"
  | "delete";

export type BulkAction = "trash" | "restore" | "delete";

export const ACTION_LABEL: Record<EditorButton, string> = {
  draft: "Save draft",
  publish: "Publish",
  update: "Update",
  pending: "Submit for review",
  trash: "Move to Trash",
  restore: "Restore",
  delete: "Delete permanently",
};

/** Status tabs. `id` is the `status` query sent to `/wp/v2/posts`. */
export const POST_TABS = [
  { id: "any", label: "All" },
  { id: "publish", label: "Published" },
  { id: "draft", label: "Drafts" },
  { id: "private", label: "Private" },
  { id: "trash", label: "Trash" },
] as const;

export type PostTab = (typeof POST_TABS)[number]["id"];

export type TermRef = { id: number; name: string; parent: number };

export type EditorSnapshot = {
  title: string;
  excerpt: string;
  slug: string;
  /** Current editor HTML. Ignored on save until `contentDirty`. */
  content: string;
  contentDirty: boolean;
  /** `content.raw` from the post being edited. Sent unchanged when the user has not edited. */
  originalContent: string;
  status: string;
  /** Site-local `YYYY-MM-DDTHH:mm` or with seconds. */
  date: string;
  dateDirty: boolean;
  sticky: boolean;
  categories: number[];
  tags: number[];
  featuredMedia: number;
  password: string;
  /** Page parent. `0` is the top level. Posts leave this at `0`. */
  parent: number;
  /** Page `menu_order`. Posts leave this at `0`. */
  menuOrder: number;
  creating: boolean;
};

export type PageNode = {
  id: number;
  title: string;
  parent: number;
  menuOrder: number;
};

export type PageRow = PageNode & { depth: number };

export type PostRef = { id: number; author: number; status: string };

export type ListRequest = {
  pagination: { page: number; perPage: number };
  sort: { field: string; order: "ASC" | "DESC" };
  filter: Record<string, unknown>;
};

const STATUS_LABEL: Record<string, string> = {
  publish: "Published",
  draft: "Draft",
  pending: "Pending",
  private: "Private",
  future: "Scheduled",
  trash: "Trash",
};

export function can(caps: Caps, name: string): boolean {
  return caps[name] === true;
}

export function canCreate(caps: Caps, kind: ContentKind = "posts"): boolean {
  return can(caps, typeCaps(kind).edit);
}

export function canCreatePosts(caps: Caps): boolean {
  return canCreate(caps, "posts");
}

export function canPublish(caps: Caps, kind: ContentKind = "posts"): boolean {
  return can(caps, typeCaps(kind).publish);
}

/** Sticky needs `publish_posts` or `edit_others_posts`, matching the write handler. Pages have no sticky flag. */
export function canStick(caps: Caps, kind: ContentKind = "posts"): boolean {
  if (kind !== "posts") {
    return false;
  }
  return can(caps, "publish_posts") || can(caps, "edit_others_posts");
}

/** `map_meta_cap` for `edit_post` / `edit_page`. */
export function canEditPost(
  caps: Caps,
  userId: number,
  author: number,
  status: string,
  kind: ContentKind = "posts",
): boolean {
  return allows(caps, editCaps(kind, userId, author, status));
}

/** `map_meta_cap` for `delete_post` / `delete_page`. */
export function canDeletePost(
  caps: Caps,
  userId: number,
  author: number,
  status: string,
  kind: ContentKind = "posts",
): boolean {
  return allows(caps, deleteCaps(kind, userId, author, status));
}

export function editorButtons(input: {
  creating: boolean;
  status: string;
  caps: Caps;
  userId: number;
  author: number;
  kind?: ContentKind;
}): EditorButton[] {
  const { creating, status, caps, userId, author } = input;
  const kind = input.kind ?? "posts";
  if (creating) {
    if (!canCreate(caps, kind)) {
      return [];
    }
    return canPublish(caps, kind) ? ["draft", "publish"] : ["draft", "pending"];
  }
  if (status === "trash") {
    const buttons: EditorButton[] = [];
    if (canEditPost(caps, userId, author, status, kind)) {
      buttons.push("restore");
    }
    if (canDeletePost(caps, userId, author, status, kind)) {
      buttons.push("delete");
    }
    return buttons;
  }
  if (!canEditPost(caps, userId, author, status, kind)) {
    return [];
  }
  const buttons: EditorButton[] = ["draft"];
  if (canPublish(caps, kind)) {
    if (status === "draft" || status === "pending" || status === "auto-draft" || creating) {
      buttons.push("publish");
    }
  } else {
    buttons.push("pending");
  }
  if (!creating) {
    buttons.push("update");
  }
  if (canDeletePost(caps, userId, author, status, kind)) {
    buttons.push("trash");
  }
  return buttons;
}

export function visibleBulkActions(
  tab: string,
  selected: PostRef[],
  caps: Caps,
  userId: number,
  kind: ContentKind = "posts",
): BulkAction[] {
  if (selected.length === 0) {
    return [];
  }
  if (tab === "trash") {
    const actions: BulkAction[] = [];
    if (selected.every((post) => canEditPost(caps, userId, post.author, post.status, kind))) {
      actions.push("restore");
    }
    if (selected.every((post) => canDeletePost(caps, userId, post.author, post.status, kind))) {
      actions.push("delete");
    }
    return actions;
  }
  if (selected.every((post) => canDeletePost(caps, userId, post.author, post.status, kind))) {
    return ["trash"];
  }
  return [];
}

export function statusChoices(
  caps: Caps,
  current: string,
  kind: ContentKind = "posts",
): { value: string; label: string }[] {
  if (current === "trash") {
    return [{ value: "trash", label: "Trash" }];
  }
  const choices = [
    { value: "draft", label: "Draft" },
    { value: "pending", label: "Pending review" },
  ];
  if (canPublish(caps, kind) || current === "private") {
    choices.push({ value: "private", label: "Private" });
  }
  if (canPublish(caps, kind) || current === "publish") {
    choices.push({ value: "publish", label: "Published" });
  }
  if (current === "future") {
    choices.push({ value: "future", label: "Scheduled" });
  }
  return choices;
}

/**
 * List query for the posts screen.
 *
 * `any` is every status except trash. Search and category are omitted when empty.
 * `context=view` lists posts the user can read. `context=edit` on this server
 * keeps only posts they can edit, so other people's published posts would vanish
 * for an author.
 */
export function postListQuery(input: {
  status: string;
  search: string;
  categoryId: number | null;
  page: number;
  perPage: number;
}): ListRequest {
  const filter: Record<string, unknown> = {
    status: input.status || "any",
    context: "view",
  };
  const search = input.search.trim();
  if (search) {
    filter.search = search;
  }
  if (input.categoryId !== null && input.categoryId > 0) {
    filter.categories = input.categoryId;
  }
  return {
    pagination: { page: input.page, perPage: input.perPage },
    sort: { field: "date", order: "DESC" },
    filter,
  };
}

/** First visit of the posts screen: every non-trashed status, newest first. */
export const defaultPostListFilter = postListQuery({
  status: "any",
  search: "",
  categoryId: null,
  page: 1,
  perPage: 20,
}).filter;

export function dateStatusText(status: string, date: string): string {
  const label = STATUS_LABEL[status] ?? status;
  const when = date ? date.replace("T", " ").slice(0, 16) : "";
  return when ? `${label} ${when}` : label;
}

/** Parents before children, siblings by name. A missing parent is a root. */
export function categoryTree(terms: TermRef[]): { id: number; name: string; depth: number }[] {
  const known = new Set(terms.map((term) => term.id));
  const byParent = new Map<number, TermRef[]>();
  for (const term of terms) {
    const parent = term.parent > 0 && known.has(term.parent) ? term.parent : 0;
    const list = byParent.get(parent) ?? [];
    list.push(term);
    byParent.set(parent, list);
  }
  for (const list of byParent.values()) {
    list.sort((left, right) => left.name.localeCompare(right.name) || left.id - right.id);
  }
  const out: { id: number; name: string; depth: number }[] = [];
  const seen = new Set<number>();
  const walk = (parent: number, depth: number) => {
    for (const term of byParent.get(parent) ?? []) {
      if (seen.has(term.id)) {
        continue;
      }
      seen.add(term.id);
      out.push({ id: term.id, name: term.name, depth });
      walk(term.id, depth + 1);
    }
  };
  walk(0, 0);
  return out;
}

/**
 * Parents before children. Siblings sort by menu order, then title, then id.
 * A parent that is missing, or the page itself, is a root. A cycle that never
 * reaches a root is opened at the earliest sibling and walked from there.
 */
export function pageTree(pages: PageNode[]): PageRow[] {
  const known = new Set(pages.map((page) => page.id));
  const byParent = new Map<number, PageNode[]>();
  for (const page of pages) {
    const parent =
      page.parent > 0 && page.parent !== page.id && known.has(page.parent) ? page.parent : 0;
    const list = byParent.get(parent) ?? [];
    list.push(page);
    byParent.set(parent, list);
  }
  for (const list of byParent.values()) {
    sortPages(list);
  }
  const out: PageRow[] = [];
  const seen = new Set<number>();
  const walk = (parent: number, depth: number) => {
    for (const page of byParent.get(parent) ?? []) {
      if (seen.has(page.id)) {
        continue;
      }
      seen.add(page.id);
      out.push({ ...page, depth });
      walk(page.id, depth + 1);
    }
  };
  walk(0, 0);
  const stranded = pages.filter((page) => !seen.has(page.id));
  sortPages(stranded);
  for (const page of stranded) {
    if (seen.has(page.id)) {
      continue;
    }
    seen.add(page.id);
    out.push({ ...page, depth: 0 });
    walk(page.id, 1);
  }
  return out;
}

/** Pages offered as a parent. The page itself and its descendants are omitted. */
export function parentChoices(pages: PageNode[], pageId: number | null): PageRow[] {
  if (pageId === null || pageId <= 0) {
    return pageTree(pages);
  }
  return pageTree(pages).filter((page) => !parentCreatesCycle(pages, pageId, page.id));
}

/**
 * True when `parentId` is this page or a page under it.
 * A cycle that does not include this page is not a reason to reject another parent.
 */
export function parentCreatesCycle(pages: PageNode[], pageId: number, parentId: number): boolean {
  if (parentId <= 0 || pageId <= 0) {
    return false;
  }
  if (parentId === pageId) {
    return true;
  }
  const parentOf = new Map(pages.map((page) => [page.id, page.parent]));
  const seen = new Set<number>();
  let cursor = parentId;
  while (cursor > 0) {
    if (cursor === pageId) {
      return true;
    }
    if (seen.has(cursor)) {
      return false;
    }
    seen.add(cursor);
    cursor = parentOf.get(cursor) ?? 0;
  }
  return false;
}

/** List query for the pages screen. Same tabs as posts, ordered for the hierarchy. */
export function pageListQuery(input: {
  status: string;
  search: string;
  page: number;
  perPage: number;
}): ListRequest {
  const filter: Record<string, unknown> = {
    status: input.status || "any",
    context: "view",
  };
  const search = input.search.trim();
  if (search) {
    filter.search = search;
  }
  return {
    pagination: { page: input.page, perPage: input.perPage },
    sort: { field: "menu_order", order: "ASC" },
    filter,
  };
}

/** First visit of the pages screen: every non-trashed status, menu order first. */
export const defaultPageListFilter = pageListQuery({
  status: "any",
  search: "",
  page: 1,
  perPage: 100,
}).filter;

export const PAGE_LIST_PER_PAGE = 100;

function sortPages(list: PageNode[]): void {
  list.sort(
    (left, right) =>
      left.menuOrder - right.menuOrder || left.title.localeCompare(right.title) || left.id - right.id,
  );
}

export function emptyForm(nowMs: number, offsetSeconds: number): EditorSnapshot {
  return {
    title: "",
    excerpt: "",
    slug: "",
    content: "",
    contentDirty: false,
    originalContent: "",
    status: "draft",
    date: siteNowInput(nowMs, offsetSeconds),
    dateDirty: false,
    sticky: false,
    categories: [],
    tags: [],
    featuredMedia: 0,
    password: "",
    parent: 0,
    menuOrder: 0,
    creating: true,
  };
}

export function formFromRecord(record: unknown, nowMs: number, offsetSeconds: number): EditorSnapshot {
  if (!record || typeof record !== "object") {
    return emptyForm(nowMs, offsetSeconds);
  }
  const row = record as Record<string, unknown>;
  const content = rawText(row.content);
  const date = typeof row.date === "string" ? row.date : "";
  return {
    title: rawText(row.title),
    excerpt: rawText(row.excerpt),
    slug: typeof row.slug === "string" ? row.slug : "",
    content,
    contentDirty: false,
    originalContent: content,
    status: typeof row.status === "string" && row.status !== "" ? row.status : "draft",
    date: date || siteNowInput(nowMs, offsetSeconds),
    dateDirty: false,
    sticky: row.sticky === true,
    categories: idList(row.categories),
    tags: idList(row.tags),
    featuredMedia: typeof row.featured_media === "number" ? row.featured_media : 0,
    password: typeof row.password === "string" ? row.password : "",
    parent: positiveId(row.parent),
    menuOrder: wholeNumber(row.menu_order),
    creating: false,
  };
}

/**
 * Body for `POST /wp/v2/posts` and `POST /wp/v2/posts/{id}`.
 *
 * Content is `originalContent` until the user edits. A date is sent only after
 * the user changes it, so a floating draft keeps floating. Publish more than
 * a minute ahead is `future`, the same rule as `adjust_publish_status`.
 */
export function editorSavePayload(
  action: SaveAction,
  form: EditorSnapshot,
  caps: Caps,
  nowMs: number,
  offsetSeconds: number,
  kind: ContentKind = "posts",
): Record<string, unknown> {
  if (action === "restore") {
    return { status: "draft" };
  }
  const status = resolveStatus(action, form, caps, nowMs, offsetSeconds, kind);
  const body: Record<string, unknown> = {
    title: form.title,
    content: form.contentDirty ? form.content : form.originalContent,
    excerpt: form.excerpt,
    status,
    featured_media: form.featuredMedia > 0 ? form.featuredMedia : 0,
  };
  // An empty slug on create lets the server keep a draft nameless and name a
  // published post from its title. An update sends the field so clearing it sticks.
  if (!(form.creating && form.slug.trim() === "")) {
    body.slug = form.slug;
  }
  if (kind === "pages") {
    body.parent = form.parent > 0 ? form.parent : 0;
    body.menu_order = wholeNumber(form.menuOrder);
  } else {
    body.tags = form.tags;
    if (!(form.creating && form.categories.length === 0)) {
      body.categories = form.categories;
    }
    if (canStick(caps, kind) && form.password === "") {
      body.sticky = status === "private" ? false : form.sticky;
    }
  }
  if (form.dateDirty) {
    const date = restDate(form.date);
    if (date) {
      body.date = date;
    }
  }
  return body;
}

/**
 * Raw fields a `context=edit` post must echo for a body this screen sent.
 * Rendered HTML is not compared. An omitted date is not compared.
 */
export function writeMatchesReadBack(payload: Record<string, unknown>, record: unknown): boolean {
  if (!record || typeof record !== "object") {
    return false;
  }
  const row = record as Record<string, unknown>;
  if (typeof payload.title === "string" && rawText(row.title) !== payload.title) {
    return false;
  }
  if (typeof payload.content === "string" && rawText(row.content) !== payload.content) {
    return false;
  }
  if (typeof payload.excerpt === "string" && rawText(row.excerpt) !== payload.excerpt) {
    return false;
  }
  if (typeof payload.status === "string" && row.status !== payload.status) {
    return false;
  }
  if (typeof payload.slug === "string" && row.slug !== payload.slug) {
    return false;
  }
  if (typeof payload.sticky === "boolean" && row.sticky !== payload.sticky) {
    return false;
  }
  if (typeof payload.featured_media === "number" && row.featured_media !== payload.featured_media) {
    return false;
  }
  if (typeof payload.date === "string" && row.date !== payload.date) {
    return false;
  }
  if (Array.isArray(payload.categories) && !sameIds(payload.categories, row.categories)) {
    return false;
  }
  if (Array.isArray(payload.tags) && !sameIds(payload.tags, row.tags)) {
    return false;
  }
  if (typeof payload.parent === "number" && row.parent !== payload.parent) {
    return false;
  }
  if (typeof payload.menu_order === "number" && row.menu_order !== payload.menu_order) {
    return false;
  }
  return true;
}

/** Drop scripts and event handlers. The original string is kept when the user has not edited. */
export function cleanHtml(input: string): string {
  return input
    .replace(/<script\b[^>]*>[\s\S]*?<\/script>/gi, "")
    .replace(/<style\b[^>]*>[\s\S]*?<\/style>/gi, "")
    .replace(/\s+on[a-z]+\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)/gi, "")
    .replace(/javascript:/gi, "");
}

/**
 * Seconds east of UTC from the REST index `gmt_offset`.
 *
 * That number is the offset `adjust_publish_status` uses. Named zones such as
 * `Europe/Berlin` are not looked up here: this server keeps the stored offset
 * for them, including across daylight-saving changes.
 */
export function offsetSecondsAt(gmtOffsetHours: number): number {
  if (!Number.isFinite(gmtOffsetHours)) {
    return 0;
  }
  return Math.round(gmtOffsetHours * 3600);
}

/** Site-local clock as `YYYY-MM-DDTHH:mm`, for `datetime-local`. */
export function siteNowInput(nowMs: number, offsetSeconds: number): string {
  const shifted = new Date(nowMs + offsetSeconds * 1000);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${shifted.getUTCFullYear()}-${pad(shifted.getUTCMonth() + 1)}-${pad(shifted.getUTCDate())}T${pad(shifted.getUTCHours())}:${pad(shifted.getUTCMinutes())}`;
}

/** Primary editor button. Save draft stays "Save draft" and is not this label. */
export function publishLabel(
  status: string,
  date: string,
  dateDirty: boolean,
  nowMs: number,
  offsetSeconds: number,
): string {
  if (status === "private") {
    return "Save as private";
  }
  if (status === "pending") {
    return "Save as pending";
  }
  const scheduled =
    status === "future" ||
    (dateDirty && adjustPublishStatus("publish", restDate(date) ?? date, nowMs, offsetSeconds) === "future");
  return scheduled ? "Schedule" : "Publish";
}

export function restDate(value: string): string | null {
  const match = /^(\d{4}-\d{2}-\d{2})[T ](\d{2}:\d{2})(?::(\d{2}))?/.exec(value.trim());
  if (!match) {
    return null;
  }
  return `${match[1]}T${match[2]}:${match[3] ?? "00"}`;
}

/**
 * `adjust_publish_status`: publish at least 60 seconds ahead becomes `future`,
 * and a future date inside that window becomes `publish`.
 */
export function adjustPublishStatus(
  status: string,
  dateLocal: string,
  nowMs: number,
  offsetSeconds: number,
): string {
  if (status !== "publish" && status !== "future") {
    return status;
  }
  const when = clockUnix(dateLocal);
  if (when === null) {
    return status;
  }
  // The server compares whole Unix seconds (`now_unix`), not milliseconds.
  const delta = when - (Math.trunc(nowMs / 1000) + offsetSeconds);
  if (status === "publish" && delta >= 60) {
    return "future";
  }
  if (status === "future" && delta < 60) {
    return "publish";
  }
  return status;
}

function resolveStatus(
  action: SaveAction,
  form: EditorSnapshot,
  caps: Caps,
  nowMs: number,
  offsetSeconds: number,
  kind: ContentKind,
): string {
  if (action === "draft") {
    return "draft";
  }
  if (action === "pending") {
    return "pending";
  }
  // Publish keeps an explicit private or pending choice. Draft and publish
  // both go out as publish, and a date at least a minute ahead becomes future.
  let status =
    action === "publish"
      ? form.status === "private" || form.status === "pending"
        ? form.status
        : "publish"
      : form.status;
  if (!canPublish(caps, kind) && (status === "publish" || status === "private" || status === "future")) {
    status = action === "publish" ? "pending" : form.status === "private" ? "draft" : form.status;
    if (status === "publish" || status === "private" || status === "future") {
      status = "draft";
    }
  }
  if (!form.dateDirty) {
    return status;
  }
  const date = restDate(form.date);
  if (!date) {
    return status;
  }
  return adjustPublishStatus(status, date, nowMs, offsetSeconds);
}

function clockUnix(value: string): number | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2})(?::(\d{2}))?/.exec(value.trim());
  if (!match) {
    return null;
  }
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  const hour = Number(match[4]);
  const minute = Number(match[5]);
  const second = Number(match[6] ?? "0");
  if (month < 1 || month > 12 || day < 1 || day > 31 || hour > 23 || minute > 59 || second > 59) {
    return null;
  }
  return Date.UTC(year, month - 1, day, hour, minute, second) / 1000;
}

function allows(caps: Caps, required: string[]): boolean {
  return required.every((cap) => can(caps, cap));
}

type PrimitiveCaps = {
  edit: string;
  editOthers: string;
  editPublished: string;
  editPrivate: string;
  delete: string;
  deleteOthers: string;
  deletePublished: string;
  deletePrivate: string;
  publish: string;
};

function typeCaps(kind: ContentKind): PrimitiveCaps {
  if (kind === "pages") {
    return {
      edit: "edit_pages",
      editOthers: "edit_others_pages",
      editPublished: "edit_published_pages",
      editPrivate: "edit_private_pages",
      delete: "delete_pages",
      deleteOthers: "delete_others_pages",
      deletePublished: "delete_published_pages",
      deletePrivate: "delete_private_pages",
      publish: "publish_pages",
    };
  }
  return {
    edit: "edit_posts",
    editOthers: "edit_others_posts",
    editPublished: "edit_published_posts",
    editPrivate: "edit_private_posts",
    delete: "delete_posts",
    deleteOthers: "delete_others_posts",
    deletePublished: "delete_published_posts",
    deletePrivate: "delete_private_posts",
    publish: "publish_posts",
  };
}

function editCaps(kind: ContentKind, userId: number, author: number, status: string): string[] {
  const names = typeCaps(kind);
  if (author !== 0 && userId === author) {
    if (status === "publish" || status === "future") {
      return [names.editPublished];
    }
    return [names.edit];
  }
  if (status === "publish" || status === "future") {
    return [names.editOthers, names.editPublished];
  }
  if (status === "private") {
    return [names.editOthers, names.editPrivate];
  }
  return [names.editOthers];
}

function deleteCaps(kind: ContentKind, userId: number, author: number, status: string): string[] {
  const names = typeCaps(kind);
  if (author !== 0 && userId === author) {
    if (status === "publish" || status === "future") {
      return [names.deletePublished];
    }
    return [names.delete];
  }
  if (status === "publish" || status === "future") {
    return [names.deleteOthers, names.deletePublished];
  }
  if (status === "private") {
    return [names.deleteOthers, names.deletePrivate];
  }
  return [names.deleteOthers];
}

function positiveId(value: unknown): number {
  if (typeof value === "number" && Number.isFinite(value) && value > 0) {
    return Math.trunc(value);
  }
  return 0;
}

function wholeNumber(value: unknown): number {
  if (typeof value === "number" && Number.isFinite(value)) {
    return Math.trunc(value);
  }
  if (typeof value === "string" && /^-?\d+$/.test(value)) {
    return Number(value);
  }
  return 0;
}

function idList(value: unknown): number[] {
  if (!Array.isArray(value)) {
    return [];
  }
  return value.filter((item): item is number => typeof item === "number" && Number.isFinite(item));
}

function sameIds(left: unknown[], right: unknown): boolean {
  if (!Array.isArray(right)) {
    return false;
  }
  const sort = (values: unknown[]) =>
    values
      .filter((item): item is number => typeof item === "number")
      .slice()
      .sort((a, b) => a - b)
      .join(",");
  return sort(left) === sort(right);
}
