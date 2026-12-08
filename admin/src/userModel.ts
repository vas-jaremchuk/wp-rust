/** Read-only users list. `context=edit` is sent only when `list_users` is set. */

export type UserRow = {
  id: number;
  name: string;
  username: string;
  email: string;
  role: string;
  posts: number | null;
};

export function usersListParams(caps: Record<string, boolean> | undefined, page = 1) {
  return {
    pagination: { page, perPage: 100 },
    sort: { field: "name" as const, order: "ASC" as const },
    filter: caps?.list_users ? { context: "edit" } : {},
  };
}

/**
 * Published posts by this author. The total is `X-WP-Total`.
 * `context=view` replaces the data provider's edit context, which is refused
 * without `edit_posts` and would fail the whole users list.
 */
export function postCountParams(authorId: number) {
  return {
    pagination: { page: 1, perPage: 1 },
    sort: { field: "date" as const, order: "DESC" as const },
    filter: { author: authorId, status: "publish", context: "view" },
  };
}

export function userTableRow(
  record: Record<string, unknown>,
  posts: number | null,
): UserRow | null {
  const id = typeof record.id === "number" ? record.id : Number(record.id);
  if (!Number.isFinite(id)) {
    return null;
  }
  const roles = Array.isArray(record.roles)
    ? record.roles.filter((role): role is string => typeof role === "string" && role !== "")
    : [];
  const username =
    typeof record.username === "string" && record.username !== ""
      ? record.username
      : typeof record.slug === "string"
        ? record.slug
        : "";
  return {
    id,
    name: typeof record.name === "string" ? record.name : "",
    username,
    email: typeof record.email === "string" ? record.email : "",
    role: roles.map(roleLabel).join(", "),
    posts,
  };
}

function roleLabel(role: string): string {
  const words = role.replaceAll("_", " ");
  return words.charAt(0).toUpperCase() + words.slice(1);
}
