import { afterEach, describe, expect, it, vi } from "vitest";
import { writeSession } from "./api";
import { createDataProvider } from "./dataProvider";

const provider = createDataProvider("http://wp.test");

type Call = { url: string; init?: RequestInit };

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("wpDataProvider", () => {
  it("reads X-WP-Total and sends page, order, search, and filters", async () => {
    const calls = stubFetch(async (url) => {
      const parsed = new URL(url);
      expect(parsed.origin + parsed.pathname).toBe("http://wp.test/wp-json/wp/v2/posts");
      expect(parsed.searchParams.get("page")).toBe("2");
      expect(parsed.searchParams.get("per_page")).toBe("5");
      expect(parsed.searchParams.get("orderby")).toBe("title");
      expect(parsed.searchParams.get("order")).toBe("asc");
      expect(parsed.searchParams.get("search")).toBe("hello");
      expect(parsed.searchParams.get("status")).toBe("draft");
      expect(parsed.searchParams.get("categories")).toBe("2,3");
      expect(parsed.searchParams.get("author")).toBe("4");
      expect(parsed.searchParams.get("sticky")).toBe("false");
      expect(parsed.searchParams.get("context")).toBe("edit");
      return jsonResponse([{ id: 7, title: { rendered: "Hello" } }], 200, {
        "X-WP-Total": "42",
        "X-WP-TotalPages": "9",
      });
    });

    const result = await provider.getList("posts", {
      pagination: { page: 2, perPage: 5 },
      sort: { field: "title", order: "ASC" },
      filter: { q: "hello", status: "draft", categories: [2, 3], author: 4, sticky: false },
    });

    expect(result.total).toBe(42);
    expect(result.data).toHaveLength(1);
    expect(calls).toHaveLength(1);
    expect(header(calls[0], "Authorization")).toBe("");
  });

  it("sends the application password as Basic and keeps it out of localStorage", async () => {
    const local = installStorage();
    writeSession({
      username: "admin",
      password: "app-secret",
      user: { id: 1, name: "Admin", slug: "admin", roles: ["administrator"], capabilities: {} },
    });
    const calls = stubFetch(async () => jsonResponse({ id: 3, title: { raw: "Hi" } }));

    await provider.getOne("posts", { id: 3 });

    const authorization = header(calls[0], "Authorization");
    expect(authorization.startsWith("Basic ")).toBe(true);
    expect(atob(authorization.slice("Basic ".length))).toBe("admin:app-secret");
    expect(local.setItem).not.toHaveBeenCalled();
    expect(calls[0]?.url).toBe("http://wp.test/wp-json/wp/v2/posts/3?context=edit");
  });

  it("loads getMany through include and skips an empty id list", async () => {
    const calls = stubFetch(async (url) => {
      const parsed = new URL(url);
      expect(parsed.searchParams.get("include")).toBe("8,1");
      expect(parsed.searchParams.get("per_page")).toBe("2");
      expect(parsed.searchParams.get("orderby")).toBe("include");
      return jsonResponse([
        { id: 8, name: "News" },
        { id: 1, name: "Uncategorized" },
      ]);
    });

    const many = await provider.getMany("categories", { ids: [8, 1] });
    expect(many.data.map((record) => record.id)).toEqual([8, 1]);
    expect(calls).toHaveLength(1);

    const none = await provider.getMany("categories", { ids: [] });
    expect(none.data).toEqual([]);
    expect(calls).toHaveLength(1);
  });

  it("creates and updates with POST", async () => {
    const calls = stubFetch(async (_url, init) =>
      jsonResponse({ id: 9, title: { raw: String(init?.body) } }),
    );

    await provider.create("posts", { data: { title: "New", status: "draft" } });
    await provider.update("pages", { id: 9, data: { title: "Edited" }, previousData: { id: 9 } });

    expect(calls[0]?.init?.method).toBe("POST");
    expect(calls[0]?.url).toBe("http://wp.test/wp-json/wp/v2/posts");
    expect(calls[0]?.init?.body).toBe(JSON.stringify({ title: "New", status: "draft" }));
    expect(header(calls[0], "Content-Type")).toBe("application/json");
    expect(calls[1]?.init?.method).toBe("POST");
    expect(calls[1]?.url).toBe("http://wp.test/wp-json/wp/v2/pages/9");
    expect(calls[1]?.init?.body).toBe(JSON.stringify({ title: "Edited" }));
  });

  it("trashes unless force is set, and returns previous on a forced delete", async () => {
    const calls = stubFetch(async (url) => {
      if (url.includes("force=true")) {
        return jsonResponse({ deleted: true, previous: { id: 4, status: "trash" } });
      }
      return jsonResponse({ id: 4, status: "trash" });
    });

    const trashed = await provider.delete("posts", { id: 4 });
    expect(calls[0]?.init?.method).toBe("DELETE");
    expect(calls[0]?.url).toBe("http://wp.test/wp-json/wp/v2/posts/4");
    expect(trashed.data).toEqual({ id: 4, status: "trash" });

    const removed = await provider.delete("posts", { id: 4, meta: { force: true } });
    expect(calls[1]?.url).toBe("http://wp.test/wp-json/wp/v2/posts/4?force=true");
    expect(removed.data).toEqual({ id: 4, status: "trash" });
  });

  it("maps a WordPress error body onto status, code, and a plain message", async () => {
    stubFetch(async () =>
      jsonResponse(
        {
          code: "rest_post_invalid_id",
          message: "<strong>Error:</strong> Invalid post ID.",
          data: { status: 404 },
        },
        404,
      ),
    );

    await expect(provider.getOne("posts", { id: 0 })).rejects.toMatchObject({
      name: "HttpError",
      message: "Error: Invalid post ID.",
      status: 404,
      code: "rest_post_invalid_id",
      body: {
        code: "rest_post_invalid_id",
        data: { status: 404 },
      },
    });
  });

  it("uses data.status when it differs from the HTTP status", async () => {
    stubFetch(async () =>
      jsonResponse(
        {
          code: "rest_forbidden",
          message: "Sorry, you are not allowed to do that.",
          data: { status: 403 },
        },
        401,
      ),
    );

    await expect(provider.getList("users", {
      pagination: { page: 1, perPage: 10 },
      sort: { field: "name", order: "ASC" },
      filter: {},
    })).rejects.toMatchObject({
      status: 403,
      code: "rest_forbidden",
      message: "Sorry, you are not allowed to do that.",
    });
  });
});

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

function jsonResponse(
  body: unknown,
  status = 200,
  extra: Record<string, string> = {},
): Response {
  const headers = new Headers({ "Content-Type": "application/json", ...extra });
  return new Response(JSON.stringify(body), { status, headers });
}

function header(call: Call | undefined, name: string): string {
  const headers = call?.init?.headers;
  if (!headers || headers instanceof Headers || Array.isArray(headers)) {
    return "";
  }
  const value = headers[name] ?? headers[name.toLowerCase()];
  return typeof value === "string" ? value : "";
}

function installStorage(): { setItem: ReturnType<typeof vi.fn> } {
  const data = new Map<string, string>();
  vi.stubGlobal("sessionStorage", {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value);
    },
    removeItem: (key: string) => {
      data.delete(key);
    },
  });
  const local = {
    getItem: vi.fn(),
    setItem: vi.fn(),
    removeItem: vi.fn(),
  };
  vi.stubGlobal("localStorage", local);
  return local;
}
