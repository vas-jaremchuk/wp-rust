/** Profile application passwords: the rows stored for wp-rust login sessions. */

export type AppPassword = {
  uuid: string;
  name: string;
  created: string;
  lastUsed: string | null;
};

export function applicationPasswordsUrl(apiBase: string, uuid?: string): string {
  const base = apiBase.replace(/\/$/, "");
  const path = `${base}/wp-json/wp/v2/users/me/application-passwords`;
  if (!uuid) {
    return path;
  }
  return `${path}/${encodeURIComponent(uuid)}`;
}

export function parseApplicationPasswords(json: unknown): AppPassword[] {
  if (!Array.isArray(json)) {
    return [];
  }
  const rows: AppPassword[] = [];
  for (const item of json) {
    if (!item || typeof item !== "object") {
      continue;
    }
    const record = item as Record<string, unknown>;
    if (typeof record.uuid !== "string" || record.uuid === "") {
      continue;
    }
    rows.push({
      uuid: record.uuid,
      name: typeof record.name === "string" ? record.name : "",
      created: typeof record.created === "string" ? record.created : "",
      lastUsed: typeof record.last_used === "string" ? record.last_used : null,
    });
  }
  return rows;
}

export function lastUsedLabel(value: string | null): string {
  return value && value !== "" ? value : "Never";
}
