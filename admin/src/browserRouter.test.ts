import { afterEach, describe, expect, it } from "vitest";
import { createAdminBrowserRouter } from "./browserRouter";

afterEach(() => {
  delete (globalThis as { window?: unknown }).window;
});

describe("admin browser history", () => {
  it("matches setup, login, and other /wp-admin paths instead of a hash 404", () => {
    for (const path of ["/wp-admin/", "/wp-admin/login", "/wp-admin/setup", "/wp-admin/posts/4"]) {
      const historyWindow = fakeWindow(`http://127.0.0.1:8080${path}`);
      (globalThis as { window?: unknown }).window = historyWindow;
      const router = createAdminBrowserRouter("/wp-admin", historyWindow as unknown as Window);
      expect(router.state.errors, path).toBeNull();
      expect(router.state.location.pathname, path).toBe(path);
      router.dispose();
    }
  });
});

function fakeWindow(url: string) {
  const parsed = new URL(url);
  const history = {
    state: null as unknown,
    pushState(state: unknown) {
      this.state = state;
    },
    replaceState(state: unknown) {
      this.state = state;
    },
  };
  const window = {
    location: {
      href: parsed.href,
      pathname: parsed.pathname,
      search: parsed.search,
      hash: parsed.hash,
      origin: parsed.origin,
      hostname: parsed.hostname,
      assign() {},
      replace() {},
    },
    history,
    addEventListener() {},
    removeEventListener() {},
    document: {
      querySelector() {
        return null;
      },
      createElement() {
        return {};
      },
      defaultView: null as unknown,
    },
    navigator: { userAgent: "test" },
  };
  window.document.defaultView = window;
  return window;
}
