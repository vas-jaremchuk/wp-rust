import { rawText } from "../writeBody";

/** Caps the posts screens consult. A missing or false entry is denied. */
export type Caps = Record<string, boolean>;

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
  creating: boolean;
};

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

export function canCreatePosts(caps: Caps): boolean {
  return can(caps, "edit_posts");
}

export function canPublish(caps: Caps): boolean {
  return can(caps, "publish_posts");
}

/** Sticky needs `publish_posts` or `edit_others_posts`, matching the write handler. */
export function canStick(caps: Caps): boolean {
  return can(caps, "publish_posts") || can(caps, "edit_others_posts");
}

/** `map_meta_cap` for `edit_post` on the built-in post type. */
export function canEditPost(caps: Caps, userId: number, author: number, status: string): boolean {
  return allows(caps, editCaps(userId, author, status));
}

/** `map_meta_cap` for `delete_post` on the built-in post type. */
export function canDeletePost(caps: Caps, userId: number, author: number, status: string): boolean {
  return allows(caps, deleteCaps(userId, author, status));
}

export function editorButtons(input: {
  creating: boolean;
  status: string;
  caps: Caps;
  userId: number;
  author: number;
}): EditorButton[] {
  const { creating, status, caps, userId, author } = input;
  if (creating) {
    if (!canCreatePosts(caps)) {
      return [];
    }
    return canPublish(caps) ? ["draft", "publish"] : ["draft", "pending"];
  }
  if (status === "trash") {
    const buttons: EditorButton[] = [];
    if (canEditPost(caps, userId, author, status)) {
      buttons.push("restore");
    }
    if (canDeletePost(caps, userId, author, status)) {
      buttons.push("delete");
    }
    return buttons;
  }
  if (!canEditPost(caps, userId, author, status)) {
    return [];
  }
  const buttons: EditorButton[] = ["draft"];
  if (canPublish(caps)) {
    if (status === "draft" || status === "pending" || status === "auto-draft" || creating) {
      buttons.push("publish");
    }
  } else {
    buttons.push("pending");
  }
  if (!creating) {
    buttons.push("update");
  }
  if (canDeletePost(caps, userId, author, status)) {
    buttons.push("trash");
  }
  return buttons;
}

export function visibleBulkActions(
  tab: string,
  selected: PostRef[],
  caps: Caps,
  userId: number,
): BulkAction[] {
  if (selected.length === 0) {
    return [];
  }
  if (tab === "trash") {
    const actions: BulkAction[] = [];
    if (selected.every((post) => canEditPost(caps, userId, post.author, post.status))) {
      actions.push("restore");
    }
    if (selected.every((post) => canDeletePost(caps, userId, post.author, post.status))) {
      actions.push("delete");
    }
    return actions;
  }
  if (selected.every((post) => canDeletePost(caps, userId, post.author, post.status))) {
    return ["trash"];
  }
  return [];
}

export function statusChoices(caps: Caps, current: string): { value: string; label: string }[] {
  if (current === "trash") {
    return [{ value: "trash", label: "Trash" }];
  }
  const choices = [
    { value: "draft", label: "Draft" },
    { value: "pending", label: "Pending review" },
  ];
  if (canPublish(caps) || current === "private") {
    choices.push({ value: "private", label: "Private" });
  }
  if (canPublish(caps) || current === "publish") {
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
): Record<string, unknown> {
  if (action === "restore") {
    return { status: "draft" };
  }
  const status = resolveStatus(action, form, caps, nowMs, offsetSeconds);
  const body: Record<string, unknown> = {
    title: form.title,
    content: form.contentDirty ? form.content : form.originalContent,
    excerpt: form.excerpt,
    status,
    tags: form.tags,
    featured_media: form.featuredMedia > 0 ? form.featuredMedia : 0,
  };
  // An empty slug on create lets the server keep a draft nameless and name a
  // published post from its title. An update sends the field so clearing it sticks.
  if (!(form.creating && form.slug.trim() === "")) {
    body.slug = form.slug;
  }
  if (!(form.creating && form.categories.length === 0)) {
    body.categories = form.categories;
  }
  if (form.dateDirty) {
    const date = restDate(form.date);
    if (date) {
      body.date = date;
    }
  }
  if (canStick(caps) && form.password === "") {
    body.sticky = status === "private" ? false : form.sticky;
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
  if (!canPublish(caps) && (status === "publish" || status === "private" || status === "future")) {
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

function editCaps(userId: number, author: number, status: string): string[] {
  if (author !== 0 && userId === author) {
    if (status === "publish" || status === "future") {
      return ["edit_published_posts"];
    }
    return ["edit_posts"];
  }
  if (status === "publish" || status === "future") {
    return ["edit_others_posts", "edit_published_posts"];
  }
  if (status === "private") {
    return ["edit_others_posts", "edit_private_posts"];
  }
  return ["edit_others_posts"];
}

function deleteCaps(userId: number, author: number, status: string): string[] {
  if (author !== 0 && userId === author) {
    if (status === "publish" || status === "future") {
      return ["delete_published_posts"];
    }
    return ["delete_posts"];
  }
  if (status === "publish" || status === "future") {
    return ["delete_others_posts", "delete_published_posts"];
  }
  if (status === "private") {
    return ["delete_others_posts", "delete_private_posts"];
  }
  return ["delete_others_posts"];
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
