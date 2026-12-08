import { afterEach, describe, expect, it, vi } from "vitest";
import { createAuthProvider } from "./authProvider";

const auth = createAuthProvider("http://wp.test");

function ready() {
  const { login, logout, checkAuth, checkError, getIdentity, getPermissions } = auth;
  if (!login || !logout || !checkAuth || !checkError || !getIdentity || !getPermissions) {
    throw new Error("auth provider is incomplete");
  }
  return { login, logout, checkAuth, checkError, getIdentity, getPermissions };
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("authProvider", () => {
  it("stores the application password in sessionStorage only", async () => {
    const { session, local } = installStorage();
    stubFetch(async (url, init) => {
      expect(url).toBe("http://wp.test/wp-json/wp-rust/v1/login");
      expect(init?.method).toBe("POST");
      expect(init?.body).toBe(JSON.stringify({ username: "admin", password: "account-secret" }));
      expect(header(init, "Authorization")).toBe("");
      return jsonResponse({
        user: { id: 1, name: "Admin", slug: "admin", roles: ["administrator"], capabilities: { read: true } },
        app_password: { uuid: "uuid", password: "app-secret" },
      });
    });

    const { login, checkAuth, getIdentity, getPermissions } = ready();
    await login({ username: " admin ", password: "account-secret" });

    const raw = session.get("wp-rust.admin") ?? "";
    expect(raw).toContain("app-secret");
    expect(raw).not.toContain("account-secret");
    expect(JSON.parse(raw)).toMatchObject({
      username: "admin",
      password: "app-secret",
      user: { id: 1, name: "Admin", roles: ["administrator"] },
    });
    expect(local.setItem).not.toHaveBeenCalled();
    await expect(checkAuth({})).resolves.toBeUndefined();
    await expect(getIdentity()).resolves.toEqual({ id: 1, fullName: "Admin" });
    await expect(getPermissions({})).resolves.toEqual(["administrator"]);
  });

  it("maps a failed login and does not keep a session", async () => {
    const { session, local } = installStorage();
    stubFetch(async () =>
      jsonResponse(
        {
          code: "incorrect_password",
          message: '<strong>Error:</strong> The password you entered for the username <strong>admin</strong> is incorrect.',
          data: { status: 401 },
        },
        401,
      ),
    );

    await expect(ready().login({ username: "admin", password: "nope" })).rejects.toMatchObject({
      message: "Error: The password you entered for the username admin is incorrect.",
      status: 401,
      code: "incorrect_password",
    });
    expect(session.size).toBe(0);
    expect(local.setItem).not.toHaveBeenCalled();
  });

  it("logs out with Basic auth and clears a 401", async () => {
    const { session } = installStorage();
    session.set(
      "wp-rust.admin",
      JSON.stringify({
        username: "admin",
        password: "app-secret",
        user: { id: 1, name: "Admin", slug: "admin", roles: [], capabilities: {} },
      }),
    );
    const calls = stubFetch(async () => jsonResponse({ deleted: true }));

    const { logout, checkError } = ready();
    await logout({});

    expect(calls[0]?.url).toBe("http://wp.test/wp-json/wp-rust/v1/logout");
    expect(calls[0]?.init?.method).toBe("POST");
    expect(atob(header(calls[0]?.init, "Authorization").slice("Basic ".length))).toBe("admin:app-secret");
    expect(session.size).toBe(0);

    session.set(
      "wp-rust.admin",
      JSON.stringify({
        username: "admin",
        password: "app-secret",
        user: { id: 1, name: "Admin", slug: "admin", roles: [], capabilities: {} },
      }),
    );
    await expect(checkError({ status: 403 })).resolves.toBeUndefined();
    expect(session.size).toBe(1);
    await expect(checkError({ status: 401 })).rejects.toBeTruthy();
    expect(session.size).toBe(0);
  });
});

function installStorage(): {
  session: Map<string, string>;
  local: { setItem: ReturnType<typeof vi.fn> };
} {
  const session = new Map<string, string>();
  vi.stubGlobal("sessionStorage", {
    getItem: (key: string) => session.get(key) ?? null,
    setItem: (key: string, value: string) => {
      session.set(key, value);
    },
    removeItem: (key: string) => {
      session.delete(key);
    },
  });
  const local = { getItem: vi.fn(), setItem: vi.fn(), removeItem: vi.fn() };
  vi.stubGlobal("localStorage", local);
  return { session, local };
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

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function header(init: RequestInit | undefined, name: string): string {
  const headers = init?.headers;
  if (!headers || headers instanceof Headers || Array.isArray(headers)) {
    return "";
  }
  const value = headers[name] ?? headers[name.toLowerCase()];
  return typeof value === "string" ? value : "";
}
