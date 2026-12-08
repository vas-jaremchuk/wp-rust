/** Category and tag screens. Writes go through `wp/v2` categories and tags. */

export type TermKind = "categories" | "tags";

export type TermForm = {
  name: string;
  slug: string;
  description: string;
  parent: number;
};

export type TermNode = {
  id: number;
  name: string;
  slug: string;
  description: string;
  count: number;
  parent: number;
};

export type TermDisplay = TermNode & { depth: number };

export function emptyTermForm(): TermForm {
  return { name: "", slug: "", description: "", parent: 0 };
}

export function termLabels(kind: TermKind): {
  singular: string;
  add: string;
  update: string;
} {
  if (kind === "categories") {
    return { singular: "Category", add: "Add New Category", update: "Update Category" };
  }
  return { singular: "Tag", add: "Add New Tag", update: "Update Tag" };
}

export function canManageTerms(caps: Record<string, boolean> | undefined): boolean {
  return caps?.manage_categories === true;
}

export function formFromTerm(term: TermNode): TermForm {
  return {
    name: term.name,
    slug: term.slug,
    description: term.description,
    parent: term.parent,
  };
}

/**
 * Create sends `name`, `description`, and `parent` for categories. An empty
 * slug is omitted so the server derives one. An update sends `slug` only when
 * the field is non-empty, so clearing it does not wipe the stored slug.
 * Returns the validation message when `name` is empty.
 */
export function termWriteBody(
  form: TermForm,
  hierarchical: boolean,
): Record<string, unknown> | string {
  const name = form.name.trim();
  if (!name) {
    return "A name is required for this term.";
  }
  const body: Record<string, unknown> = {
    name,
    description: form.description,
  };
  const slug = form.slug.trim();
  if (slug) {
    body.slug = slug;
  }
  if (hierarchical) {
    body.parent = form.parent;
  }
  return body;
}

export function readTerm(record: Record<string, unknown>): TermNode | null {
  const id = typeof record.id === "number" ? record.id : Number(record.id);
  if (!Number.isFinite(id)) {
    return null;
  }
  return {
    id,
    name: typeof record.name === "string" ? record.name : "",
    slug: typeof record.slug === "string" ? record.slug : "",
    description: typeof record.description === "string" ? record.description : "",
    count: typeof record.count === "number" ? record.count : 0,
    parent: typeof record.parent === "number" ? record.parent : 0,
  };
}

/** Parents before children. Siblings keep the order they were given. */
export function displayTerms(terms: TermNode[]): TermDisplay[] {
  const children = new Map<number, TermNode[]>();
  const ids = new Set(terms.map((term) => term.id));
  for (const term of terms) {
    const parent = term.parent > 0 && ids.has(term.parent) ? term.parent : 0;
    const list = children.get(parent) ?? [];
    list.push(term);
    children.set(parent, list);
  }
  const out: TermDisplay[] = [];
  const walk = (parent: number, depth: number) => {
    for (const term of children.get(parent) ?? []) {
      out.push({ ...term, depth });
      walk(term.id, depth + 1);
    }
  };
  walk(0, 0);
  return out;
}

/** Parent dropdown. The term being edited and its descendants are omitted. */
export function parentChoices(
  terms: TermNode[],
  editingId: number | null,
): { id: number; label: string }[] {
  const hidden = new Set<number>();
  if (editingId !== null) {
    hidden.add(editingId);
    const children = new Map<number, number[]>();
    for (const term of terms) {
      const list = children.get(term.parent) ?? [];
      list.push(term.id);
      children.set(term.parent, list);
    }
    const stack = [editingId];
    while (stack.length > 0) {
      const id = stack.pop();
      if (id === undefined) {
        break;
      }
      for (const child of children.get(id) ?? []) {
        if (!hidden.has(child)) {
          hidden.add(child);
          stack.push(child);
        }
      }
    }
  }
  return displayTerms(terms)
    .filter((term) => !hidden.has(term.id))
    .map((term) => ({
      id: term.id,
      label: `${"— ".repeat(term.depth)}${term.name}`,
    }));
}

/** True when `parentId` is the term or one of its descendants. */
export function parentCreatesCycle(
  terms: TermNode[],
  termId: number,
  parentId: number,
): boolean {
  if (parentId <= 0) {
    return false;
  }
  const parents = new Map(terms.map((term) => [term.id, term.parent]));
  let cursor = parentId;
  const seen = new Set<number>();
  while (cursor > 0 && !seen.has(cursor)) {
    if (cursor === termId) {
      return true;
    }
    seen.add(cursor);
    cursor = parents.get(cursor) ?? 0;
  }
  return false;
}
