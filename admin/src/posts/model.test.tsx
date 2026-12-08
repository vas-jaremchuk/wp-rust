import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createDataProvider } from "../dataProvider";
import {
  adjustPublishStatus,
  canDeletePost,
  categoryTree,
  editorButtons,
  editorSavePayload,
  emptyForm,
  formFromRecord,
  offsetSecondsAt,
  pageListQuery,
  pageTree,
  parentCreatesCycle,
  postListQuery,
  publishLabel,
  visibleBulkActions,
  writeMatchesReadBack,
  type Caps,
  type EditorSnapshot,
  type PageNode,
} from "./model";
import {
  CategoryTree,
  HtmlEditor,
  PageOutline,
  PageParentSelect,
  PageTitleText,
  PostEditorActions,
  PostFilterBar,
  PostStatusTabs,
} from "./widgets";

const author: Caps = {
  read: true,
  edit_posts: true,
  edit_published_posts: true,
  publish_posts: true,
  delete_posts: true,
  delete_published_posts: true,
  upload_files: true,
};

const contributor: Caps = {
  read: true,
  edit_posts: true,
  delete_posts: true,
};

const editor: Caps = {
  ...author,
  edit_others_posts: true,
  edit_private_posts: true,
  delete_others_posts: true,
  delete_published_posts: true,
  delete_private_posts: true,
  publish_posts: true,
  manage_categories: true,
};

const now = Date.parse("2026-12-08T10:00:00Z");

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("post list filters", () => {
  it("renders status counts, search, and the category filter", () => {
    const tabs = renderToStaticMarkup(
      <PostStatusTabs
        current="draft"
        counts={{ any: 10, publish: 6, draft: 2, private: 1, trash: 4 }}
        onSelect={() => {}}
      />,
    );
    expect(tabs).toContain("All");
    expect(tabs).toContain("Published");
    expect(tabs).toContain("Drafts");
    expect(tabs).toContain("Private");
    expect(tabs).toContain("Trash");
    expect(tabs).toContain("(2)");
    expect(tabs).toContain('aria-selected="true"');

    const filters = renderToStaticMarkup(
      <PostFilterBar
        search="hello"
        categoryId={3}
        categories={[
          { id: 1, name: "News", parent: 0 },
          { id: 3, name: "Guides", parent: 1 },
        ]}
        onSearch={() => {}}
        onCategory={() => {}}
      />,
    );
    expect(filters).toContain("Search posts");
    expect(filters).toContain("hello");
    expect(filters).toContain("All categories");
    expect(filters).toContain("Guides");
    expect(filters).toContain("News");
  });

  it("asks /wp/v2/posts for the tab, search, category, and page", async () => {
    const calls = stubFetch(async (url) => {
      const parsed = new URL(url);
      expect(parsed.pathname).toBe("/wp-json/wp/v2/posts");
      expect(parsed.searchParams.get("status")).toBe("draft");
      expect(parsed.searchParams.get("search")).toBe("hello");
      expect(parsed.searchParams.get("categories")).toBe("3");
      expect(parsed.searchParams.get("page")).toBe("2");
      expect(parsed.searchParams.get("per_page")).toBe("20");
      expect(parsed.searchParams.get("orderby")).toBe("date");
      expect(parsed.searchParams.get("order")).toBe("desc");
      expect(parsed.searchParams.get("context")).toBe("view");
      return jsonResponse([{ id: 1 }], 200, { "X-WP-Total": "2" });
    });
    const provider = createDataProvider("http://wp.test");
    const query = postListQuery({
      status: "draft",
      search: " hello ",
      categoryId: 3,
      page: 2,
      perPage: 20,
    });
    expect(query.filter).toEqual({
      status: "draft",
      search: "hello",
      categories: 3,
      context: "view",
    });
    const result = await provider.getList("posts", query);
    expect(result.total).toBe(2);
    expect(calls).toHaveLength(1);

    const all = postListQuery({ status: "any", search: " ", categoryId: null, page: 1, perPage: 20 });
    expect(all.filter).toEqual({ status: "any", context: "view" });
  });
});

describe("editor save payloads", () => {
  it("keeps an existing post's HTML until the content is edited", () => {
    const original = '<div class="note"><p>Keep</p></div>';
    const form = savedForm({
      originalContent: original,
      content: "<p>Keep</p>",
      contentDirty: false,
      status: "publish",
    });
    expect(editorSavePayload("update", form, author, now, 0).content).toBe(original);
    const edited = editorSavePayload("update", { ...form, contentDirty: true, content: "<p>Edited</p>" }, author, now, 0);
    expect(edited.content).toBe("<p>Edited</p>");
  });

  it("sends draft, publish, and a future date with WordPress's one-minute rule", () => {
    const form = savedForm({
      creating: true,
      categories: [],
      date: "2026-12-08T10:00",
      dateDirty: false,
    });
    const draft = editorSavePayload("draft", form, author, now, 0);
    expect(draft.status).toBe("draft");
    expect(draft.date).toBeUndefined();
    expect(draft.categories).toBeUndefined();
    expect(draft.slug).toBeUndefined();

    const soon = editorSavePayload(
      "publish",
      { ...form, date: "2026-12-08T10:00:59", dateDirty: true, categories: [2] },
      author,
      now,
      0,
    );
    expect(soon.status).toBe("publish");
    expect(soon.date).toBe("2026-12-08T10:00:59");

    const later = editorSavePayload(
      "publish",
      { ...form, date: "2026-12-08T10:02:00", dateDirty: true },
      author,
      now,
      0,
    );
    expect(later.status).toBe("future");
    expect(later.date).toBe("2026-12-08T10:02:00");
    expect(adjustPublishStatus("future", "2026-12-08T10:00:30", now, 0)).toBe("publish");
    // 900 ms into the minute still counts as the same whole second on the server.
    const sameSecond = Date.parse("2026-12-08T10:00:00.900Z");
    expect(adjustPublishStatus("publish", "2026-12-08T10:01:00", sameSecond, 0)).toBe("future");
    expect(publishLabel("draft", "2026-12-08T10:02:00", true, now, 0)).toBe("Schedule");
    expect(publishLabel("pending", "2026-12-08T10:02:00", true, now, 0)).toBe("Save as pending");
    expect(publishLabel("private", "2026-12-08T10:00", false, now, 0)).toBe("Save as private");

    const pendingChoice = editorSavePayload(
      "publish",
      savedForm({ creating: true, status: "pending" }),
      author,
      now,
      0,
    );
    expect(pendingChoice.status).toBe("pending");
    const keptSlug = editorSavePayload("update", savedForm({ slug: "kept" }), author, now, 0);
    expect(keptSlug.slug).toBe("kept");
  });

  it("uses the site offset when deciding that a publish date is scheduled", () => {
    expect(offsetSecondsAt(2)).toBe(7200);
    expect(offsetSecondsAt(Number.NaN)).toBe(0);
    const form = savedForm({
      creating: true,
      date: "2026-12-08T11:02:00",
      dateDirty: true,
    });
    const payload = editorSavePayload("publish", form, author, now, 3600);
    expect(payload.status).toBe("future");
    expect(payload.date).toBe("2026-12-08T11:02:00");
  });

  it("does not offer publish, trash, or sticky to someone who cannot do them", () => {
    expect(editorButtons({ creating: true, status: "draft", caps: author, userId: 2, author: 2 })).toEqual([
      "draft",
      "publish",
    ]);
    expect(editorButtons({ creating: true, status: "draft", caps: contributor, userId: 4, author: 4 })).toEqual([
      "draft",
      "pending",
    ]);
    expect(editorButtons({ creating: false, status: "publish", caps: author, userId: 2, author: 2 })).toEqual([
      "draft",
      "update",
      "trash",
    ]);
    expect(editorButtons({ creating: false, status: "publish", caps: contributor, userId: 4, author: 4 })).toEqual(
      [],
    );
    expect(canDeletePost(contributor, 4, 4, "draft")).toBe(true);
    expect(canDeletePost(author, 2, 9, "publish")).toBe(false);
    expect(visibleBulkActions("publish", [{ id: 1, author: 9, status: "publish" }], author, 2)).toEqual([]);
    expect(visibleBulkActions("publish", [{ id: 1, author: 9, status: "publish" }], editor, 3)).toEqual(["trash"]);
    expect(visibleBulkActions("trash", [{ id: 1, author: 2, status: "trash" }], author, 2)).toEqual([
      "restore",
      "delete",
    ]);

    const markup = renderToStaticMarkup(
      <PostEditorActions
        buttons={editorButtons({ creating: true, status: "draft", caps: contributor, userId: 4, author: 4 })}
        publishLabel="Publish"
        pending={false}
        onAction={() => {}}
      />,
    );
    expect(markup).toContain("Save draft");
    expect(markup).toContain("Submit for review");
    expect(markup).not.toContain("Publish");

    const pending = editorSavePayload("pending", savedForm({ creating: true }), contributor, now, 0);
    expect(pending.status).toBe("pending");
    expect(pending.sticky).toBeUndefined();

    const locked = editorSavePayload(
      "publish",
      savedForm({ creating: true, status: "private", password: "secret", sticky: true }),
      author,
      now,
      0,
    );
    expect(locked.status).toBe("private");
    expect(locked.sticky).toBeUndefined();
  });

  it("nests categories and shows the editor source without rewriting it", () => {
    expect(
      categoryTree([
        { id: 3, name: "Guides", parent: 1 },
        { id: 1, name: "News", parent: 0 },
        { id: 2, name: "Notes", parent: 0 },
      ]),
    ).toEqual([
      { id: 1, name: "News", depth: 0 },
      { id: 3, name: "Guides", depth: 1 },
      { id: 2, name: "Notes", depth: 0 },
    ]);
    const html = '<div class="note"><p>Keep</p></div>';
    const editor = renderToStaticMarkup(
      <HtmlEditor value={html} revision="post-1" onChange={() => {}} />,
    );
    expect(editor).toContain('data-raw="&lt;div class=&quot;note&quot;&gt;&lt;p&gt;Keep&lt;/p&gt;&lt;/div&gt;"');
    expect(editor).toContain(">HTML<");
    const tree = renderToStaticMarkup(
      <CategoryTree
        terms={[
          { id: 1, name: "News", parent: 0 },
          { id: 3, name: "Guides", parent: 1 },
        ]}
        selected={[3]}
        onToggle={() => {}}
      />,
    );
    expect(tree).toContain("News");
    expect(tree).toContain("Guides");
    expect(tree).toContain('checked=""');
  });
});

describe("page hierarchy and parent selection", () => {
  const pages: PageNode[] = [
    { id: 2, title: "About", parent: 0, menuOrder: 1 },
    { id: 3, title: "Team", parent: 2, menuOrder: 0 },
    { id: 5, title: "Alpha", parent: 0, menuOrder: 0 },
    { id: 1, title: "Home", parent: 0, menuOrder: 0 },
    { id: 4, title: "Contact", parent: 1, menuOrder: 5 },
    { id: 6, title: "Orphan", parent: 99, menuOrder: 3 },
  ];

  it("nests children under parents and orders siblings by menu order then title", () => {
    expect(pageTree(pages)).toEqual([
      { id: 5, title: "Alpha", parent: 0, menuOrder: 0, depth: 0 },
      { id: 1, title: "Home", parent: 0, menuOrder: 0, depth: 0 },
      { id: 4, title: "Contact", parent: 1, menuOrder: 5, depth: 1 },
      { id: 2, title: "About", parent: 0, menuOrder: 1, depth: 0 },
      { id: 3, title: "Team", parent: 2, menuOrder: 0, depth: 1 },
      { id: 6, title: "Orphan", parent: 99, menuOrder: 3, depth: 0 },
    ]);
    const outline = renderToStaticMarkup(<PageOutline pages={pages} />);
    const contactAt = outline.indexOf("Contact");
    const homeAt = outline.indexOf("Home");
    const aboutAt = outline.indexOf("About");
    expect(homeAt).toBeGreaterThan(-1);
    expect(contactAt).toBeGreaterThan(homeAt);
    expect(aboutAt).toBeGreaterThan(contactAt);
    expect(outline).toContain('data-depth="1"');
    expect(outline).toContain("padding-left:16px");
    expect(parentCreatesCycle(pages, 1, 4)).toBe(true);
    expect(parentCreatesCycle(pages, 1, 2)).toBe(false);
    expect(parentCreatesCycle(pages, 1, 1)).toBe(true);
    expect(parentCreatesCycle(pages, 1, 0)).toBe(false);
    const title = renderToStaticMarkup(<PageTitleText depth={2} title="Office" />);
    expect(title).toContain('data-depth="2"');
    expect(title).toContain("padding-left:32px");
    expect(title).toContain("Office");
  });

  it("keeps every page when a parent cycle never reaches the top", () => {
    expect(
      pageTree([
        { id: 2, title: "B", parent: 1, menuOrder: 1 },
        { id: 1, title: "A", parent: 2, menuOrder: 0 },
      ]),
    ).toEqual([
      { id: 1, title: "A", parent: 2, menuOrder: 0, depth: 0 },
      { id: 2, title: "B", parent: 1, menuOrder: 1, depth: 1 },
    ]);
  });

  it("omits the page and its descendants from the parent dropdown", () => {
    const markup = renderToStaticMarkup(
      <PageParentSelect pages={pages} pageId={2} parentId={1} onChange={() => {}} />,
    );
    expect(markup).toContain("(no parent)");
    expect(markup).toContain("Home");
    expect(markup).toContain("\u00a0\u00a0\u00a0Contact");
    expect(markup).toContain("Alpha");
    expect(markup).not.toContain("About");
    expect(markup).not.toContain("Team");
    expect(markup).not.toContain("own ancestor");

    const invalid = renderToStaticMarkup(
      <PageParentSelect pages={pages} pageId={2} parentId={3} onChange={() => {}} />,
    );
    expect(invalid).toContain("A page cannot be its own ancestor.");
    expect(invalid).not.toContain(">Team<");

    const chain: PageNode[] = [
      { id: 1, title: "Home", parent: 0, menuOrder: 0 },
      { id: 4, title: "Contact", parent: 1, menuOrder: 0 },
      { id: 7, title: "Office", parent: 4, menuOrder: 0 },
    ];
    expect(parentCreatesCycle(chain, 1, 7)).toBe(true);
    const grandchild = renderToStaticMarkup(
      <PageParentSelect pages={chain} pageId={1} parentId={7} onChange={() => {}} />,
    );
    expect(grandchild).toContain("A page cannot be its own ancestor.");
    expect(grandchild).not.toContain("Contact");
    expect(grandchild).not.toContain("Office");
    expect(grandchild).toContain("(no parent)");

    const missing = renderToStaticMarkup(
      <PageParentSelect pages={pages} pageId={2} parentId={99} onChange={() => {}} />,
    );
    expect(missing).toContain('value="99"');
    expect(missing).toContain("Page 99");
    expect(missing).not.toContain("own ancestor");
  });

  it("disables save buttons without disabling trash", () => {
    const markup = renderToStaticMarkup(
      <PostEditorActions
        buttons={["draft", "trash"]}
        publishLabel="Publish"
        pending={false}
        disabledButtons={["draft", "publish", "update", "pending"]}
        onAction={() => {}}
      />,
    );
    const draftAt = markup.indexOf("Save draft");
    const trashAt = markup.indexOf("Move to Trash");
    const draftButton = markup.slice(markup.lastIndexOf("<button", draftAt), draftAt);
    const trashButton = markup.slice(markup.lastIndexOf("<button", trashAt), trashAt);
    expect(draftButton).toContain("disabled");
    expect(trashButton).not.toContain("disabled");
  });

  it("sends parent and menu order and omits categories, tags, and sticky", async () => {
    const pageAuthor: Caps = {
      edit_pages: true,
      edit_published_pages: true,
      publish_pages: true,
      delete_pages: true,
      delete_published_pages: true,
    };
    expect(
      editorButtons({ creating: true, status: "draft", caps: pageAuthor, userId: 2, author: 2, kind: "pages" }),
    ).toEqual(["draft", "publish"]);
    expect(
      editorButtons({ creating: true, status: "draft", caps: author, userId: 2, author: 2, kind: "pages" }),
    ).toEqual([]);
    const payload = editorSavePayload(
      "update",
      savedForm({ parent: 1, menuOrder: 4, categories: [2], tags: [5], sticky: true }),
      pageAuthor,
      now,
      0,
      "pages",
    );
    expect(payload.parent).toBe(1);
    expect(payload.menu_order).toBe(4);
    expect(payload.categories).toBeUndefined();
    expect(payload.tags).toBeUndefined();
    expect(payload.sticky).toBeUndefined();
    expect(writeMatchesReadBack(payload, { ...editDocument(8, payload), parent: 1, menu_order: 4 })).toBe(true);

    const calls = stubFetch(async (url) => {
      const parsed = new URL(url);
      expect(parsed.pathname).toBe("/wp-json/wp/v2/pages");
      expect(parsed.searchParams.get("status")).toBe("publish");
      expect(parsed.searchParams.get("search")).toBe("about");
      expect(parsed.searchParams.get("orderby")).toBe("menu_order");
      expect(parsed.searchParams.get("order")).toBe("asc");
      expect(parsed.searchParams.get("context")).toBe("view");
      expect(parsed.searchParams.get("per_page")).toBe("100");
      return jsonResponse([], 200, { "X-WP-Total": "0" });
    });
    const provider = createDataProvider("http://wp.test");
    await provider.getList(
      "pages",
      pageListQuery({ status: "publish", search: " about ", page: 1, perPage: 100 }),
    );
    expect(calls).toHaveLength(1);
  });
});

describe("created post read-back", () => {
  it("returns the same raw fields from /wp/v2/posts/{id} that the editor sent", async () => {
    const form = savedForm({
      creating: true,
      title: "Hello",
      content: '<p class="keep">Hi</p>',
      contentDirty: true,
      originalContent: "",
      excerpt: "A note",
      slug: "hello",
      categories: [3, 2],
      tags: [5],
      sticky: true,
      featuredMedia: 29,
    });
    const payload = editorSavePayload("draft", form, editor, now, 0);
    expect(payload).toMatchObject({
      title: "Hello",
      content: '<p class="keep">Hi</p>',
      excerpt: "A note",
      slug: "hello",
      status: "draft",
      categories: [3, 2],
      tags: [5],
      sticky: true,
      featured_media: 29,
    });

    let stored: Record<string, unknown> | null = null;
    stubFetch(async (url, init) => {
      if (init?.method === "POST" && url === "http://wp.test/wp-json/wp/v2/posts") {
        stored = JSON.parse(String(init.body)) as Record<string, unknown>;
        return jsonResponse(editDocument(41, stored));
      }
      if (url === "http://wp.test/wp-json/wp/v2/posts/41?context=edit") {
        return jsonResponse(editDocument(41, stored ?? {}));
      }
      return jsonResponse({ code: "rest_no_route" }, 404);
    });

    const provider = createDataProvider("http://wp.test");
    const created = await provider.create("posts", { data: payload });
    const read = await provider.getOne("posts", { id: created.data.id });
    expect(writeMatchesReadBack(payload, read.data)).toBe(true);
    expect(read.data.content).toMatchObject({ raw: payload.content });
    expect(read.data.content.rendered).not.toBe(payload.content);
    const again = formFromRecord(read.data, now, 0);
    expect(again.originalContent).toBe(payload.content);
    expect(again.contentDirty).toBe(false);
    expect(editorSavePayload("update", again, editor, now, 0).content).toBe(payload.content);
  });
});

function savedForm(overrides: Partial<EditorSnapshot>): EditorSnapshot {
  return { ...emptyForm(now, 0), creating: false, categories: [1], ...overrides };
}

function editDocument(id: number, body: Record<string, unknown>) {
  return {
    id,
    date: typeof body.date === "string" ? body.date : "2026-12-08T10:00:00",
    slug: body.slug ?? "",
    status: body.status ?? "draft",
    sticky: body.sticky ?? false,
    featured_media: body.featured_media ?? 0,
    categories: body.categories ?? [1],
    tags: body.tags ?? [],
    author: 3,
    password: "",
    title: { raw: body.title ?? "", rendered: body.title ?? "" },
    content: {
      raw: body.content ?? "",
      rendered: "<p>Hi</p>\n",
    },
    excerpt: {
      raw: body.excerpt ?? "",
      rendered: "<p>A note</p>\n",
    },
  };
}

type Call = { url: string; init?: RequestInit };

function stubFetch(handler: (url: string, init?: RequestInit) => Promise<Response> | Response): Call[] {
  const calls: Call[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string, init?: RequestInit) => {
      calls.push({ url: input, init });
      return handler(input, init);
    }),
  );
  return calls;
}

function jsonResponse(body: unknown, status = 200, extra: Record<string, string> = {}): Response {
  const headers = new Headers({ "Content-Type": "application/json", ...extra });
  return new Response(JSON.stringify(body), { status, headers });
}
