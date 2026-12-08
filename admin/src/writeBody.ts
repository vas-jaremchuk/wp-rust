/** Fields `POST /wp/v2/posts` and `/pages` accept from a react-admin form. */
export function postWriteBody(data: Record<string, unknown>): Record<string, unknown> {
  const body: Record<string, unknown> = {
    title: rawText(data.title),
    content: rawText(data.content),
    status: typeof data.status === "string" && data.status !== "" ? data.status : "draft",
  };
  // An empty string clears the field. Omitting it would leave the stored value.
  if ("excerpt" in data) {
    body.excerpt = rawText(data.excerpt);
  }
  if ("slug" in data && (typeof data.slug === "string" || data.slug == null)) {
    body.slug = typeof data.slug === "string" ? data.slug : "";
  }
  return body;
}

/** List and edit titles. `context=edit` stores the title in `raw`, which may be empty. */
export function contentLabel(record: unknown): string {
  if (!record || typeof record !== "object" || !("title" in record)) {
    return "(no title)";
  }
  return rawText((record as { title?: unknown }).title) || "(no title)";
}

export function rawText(value: unknown): string {
  if (typeof value === "string") {
    return value;
  }
  if (value && typeof value === "object") {
    const record = value as { raw?: unknown; rendered?: unknown };
    if (typeof record.raw === "string") {
      return record.raw;
    }
    if (typeof record.rendered === "string") {
      return record.rendered;
    }
  }
  return "";
}
