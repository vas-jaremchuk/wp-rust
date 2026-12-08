import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { WpHttpError } from "./api";
import {
  LOGIN_PATH,
  SETUP_PATH,
  emptySetupValues,
  errorsFromApi,
  fetchSetupStatus,
  nextAdminLocation,
  passwordStrength,
  setupPayload,
  stepAfterFailure,
  submitSetup,
  suggestPassword,
  validateSetup,
  valuesAfterInstall,
  type SetupErrors,
  type SetupValues,
} from "./setup";
import { SetupScreen } from "./setupScreen";

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("setup routing", () => {
  it("sends every admin route to the wizard until the site is installed", () => {
    expect(nextAdminLocation(false, "/wp-admin/")).toBe(SETUP_PATH);
    expect(nextAdminLocation(false, "/wp-admin")).toBe(SETUP_PATH);
    expect(nextAdminLocation(false, "/wp-admin/login")).toBe(SETUP_PATH);
    expect(nextAdminLocation(false, "/wp-admin/posts/4")).toBe(SETUP_PATH);
    expect(nextAdminLocation(false, "/wp-admin/setup")).toBeNull();
    expect(nextAdminLocation(false, "/wp-admin/setup/")).toBeNull();
  });

  it("sends the wizard to login once the site is installed", () => {
    expect(nextAdminLocation(true, "/wp-admin/setup")).toBe(LOGIN_PATH);
    expect(nextAdminLocation(true, "/wp-admin/setup/")).toBe(LOGIN_PATH);
    expect(nextAdminLocation(true, "/wp-admin/")).toBeNull();
    expect(nextAdminLocation(true, "/wp-admin/login")).toBeNull();
  });
});

describe("setup validation", () => {
  it("accepts a complete site and maps the checkboxes onto the API body", () => {
    const values = readyValues();
    expect(validateSetup(values)).toEqual({});
    expect(setupPayload(values)).toEqual({
      title: "wp-rust",
      url: "http://127.0.0.1:8080",
      admin_user: "Ada Lovelace",
      admin_email: "admin@example.com",
      admin_password: "password",
      public: false,
      sample_content: true,
      token: "setup-token",
    });
    expect(setupPayload({ ...values, token: "  setup-token\n" }).token).toBe("setup-token");
    expect(passwordStrength("password").label).toBe("Weak");
    expect(passwordStrength("Abcdef1!").label).toBe("Medium");
    expect(passwordStrength("Abcdefghijk1").label).toBe("Strong");
  });

  it("rejects the same empty and invalid fields the installer rejects", () => {
    const errors = validateSetup({
      ...emptySetupValues(),
      token: "   ",
      title: "",
      url: `https://${"a".repeat(94)}`,
      adminUser: "admin!",
      adminPassword: " \t",
      adminEmail: "not-an-email",
    });
    expect(errors).toEqual({
      token: "Enter the setup token from the server log.",
      url: "The site URL is too long.",
      admin_user: "The username is not valid.",
      admin_password: "The password must not be empty.",
      admin_email: "The email address is not valid.",
    });
    expect(validateSetup({ ...readyValues(), url: "ftp://example.test" }).url).toBe(
      "The site URL must start with http:// or https://.",
    );
    expect(validateSetup({ ...readyValues(), adminUser: "0" }).admin_user).toBe(
      "The username is not valid.",
    );
    expect(validateSetup({ ...readyValues(), adminEmail: "a@b.c" }).admin_email).toBe(
      "The email address is not valid.",
    );
    expect(validateSetup({ ...readyValues(), adminUser: "a".repeat(61) }).admin_user).toBe(
      "The username is not valid.",
    );
    expect(validateSetup({ ...readyValues(), adminUser: "a".repeat(60) }).admin_user).toBeUndefined();
    expect(validateSetup({ ...readyValues(), adminUser: "@" }).admin_user).toBe(
      "The username is not valid.",
    );
    expect(validateSetup({ ...readyValues(), adminUser: "..." }).admin_user).toBe(
      "The username is not valid.",
    );
    expect(validateSetup({ ...readyValues(), url: `http://${"é".repeat(50)}` }).url).toBe(
      "The site URL is too long.",
    );
  });

  it("puts an API error on the matching field and a database error on the form", () => {
    expect(mapped("wp_rust_invalid_setup_token", "The setup token is missing or not valid.", 403)).toEqual([
      "token",
      "The setup token is missing or not valid.",
    ]);
    expect(mapped("wp_rust_invalid_url", "The site URL is too long.", 400)).toEqual([
      "url",
      "The site URL is too long.",
    ]);
    expect(mapped("wp_rust_invalid_username", "The username is not valid.", 400)).toEqual([
      "admin_user",
      "The username is not valid.",
    ]);
    expect(mapped("wp_rust_invalid_password", "The password must not be empty.", 400)).toEqual([
      "admin_password",
      "The password must not be empty.",
    ]);
    expect(mapped("wp_rust_invalid_email", "The email address is not valid.", 400)).toEqual([
      "admin_email",
      "The email address is not valid.",
    ]);
    expect(mapped("rest_invalid_param", "public must be a boolean", 400)).toEqual([
      "public",
      "public must be a boolean",
    ]);
    const database = errorsFromApi(apiError("rest_database_error", "The database request failed.", 500));
    expect(database.form).toBe("The database request failed.");
    expect(stepAfterFailure(database)).toBe("form");
    expect(stepAfterFailure(errorsFromApi(apiError("wp_rust_invalid_setup_token", "bad", 403)))).toBe(
      "welcome",
    );
  });
});

describe("setup screens", () => {
  it("explains where the setup token is and shows a token error on that field", () => {
    const errors = validateSetup(emptySetupValues());
    const html = renderToStaticMarkup(
      <SetupScreen
        step="welcome"
        values={emptySetupValues()}
        errors={errors}
        suggestion="Sug1!"
        needsToken
      />,
    );
    expect(html).toContain("Setup token:");
    expect(html).toContain("log line");
    expect(fieldHtml(html, "token")).toContain("Enter the setup token from the server log.");
    expect(html).not.toContain("did not report a setup token");
  });

  it("shows validation errors next to the site fields, with the password hint and suggestion", () => {
    const values: SetupValues = {
      ...emptySetupValues(),
      title: "wp-rust",
      url: "ftp://example.test",
      adminUser: "admin!",
      adminPassword: "",
      adminEmail: "not-an-email",
    };
    const html = renderToStaticMarkup(
      <SetupScreen
        step="form"
        values={{ ...values, url: "http://127.0.0.1:8080", adminPassword: "password" }}
        errors={validateSetup(values)}
        suggestion="Sug1!"
        needsToken
      />,
    );
    expect(fieldHtml(html, "url")).toContain('value="http://127.0.0.1:8080"');
    expect(fieldHtml(html, "url")).toContain("The site URL must start with http:// or https://.");
    expect(fieldHtml(html, "admin_user")).toContain("The username is not valid.");
    expect(fieldHtml(html, "admin_email")).toContain("The email address is not valid.");
    expect(fieldHtml(html, "admin_password")).toContain("The password must not be empty.");
    expect(fieldHtml(html, "admin_password")).toContain('type="password"');
    expect(fieldHtml(html, "admin_password")).toMatch(/auto[Cc]omplete="off"/);
    expect(fieldHtml(html, "admin_password")).toContain('data-strength="weak"');
    expect(fieldHtml(html, "admin_password")).toContain("Sug1!");
    expect(fieldHtml(html, "admin_password")).toContain("Use suggested password");
    expect(fieldHtml(html, "title")).not.toContain("field-error");
    expect(html).toContain("Discourage search engines from indexing this site");
    expect(html).toContain("Add sample content");
    expect(fieldHtml(html, "admin_email")).not.toContain("The username is not valid.");
  });

  it("shows an API error inside the field it belongs to", () => {
    const html = renderToStaticMarkup(
      <SetupScreen
        step="form"
        values={readyValues()}
        errors={errorsFromApi(apiError("wp_rust_invalid_email", "The email address is not valid.", 400))}
        suggestion="Sug1!"
        needsToken
      />,
    );
    expect(fieldHtml(html, "admin_email")).toContain("The email address is not valid.");
    expect(fieldHtml(html, "admin_password")).not.toContain("The email address is not valid.");
    expect(fieldHtml(html, "url")).not.toContain("field-error");

    const visibility = renderToStaticMarkup(
      <SetupScreen
        step="form"
        values={readyValues()}
        errors={errorsFromApi(apiError("rest_invalid_param", "public must be a boolean", 400))}
        suggestion="Sug1!"
        needsToken
      />,
    );
    expect(fieldHtml(visibility, "public")).toContain("public must be a boolean");
    expect(fieldHtml(visibility, "admin_email")).not.toContain("public must be a boolean");

    const database = renderToStaticMarkup(
      <SetupScreen
        step="form"
        values={readyValues()}
        errors={errorsFromApi(apiError("rest_database_error", "The database request failed.", 500))}
        suggestion="Sug1!"
        needsToken
      />,
    );
    expect(database).toContain('role="alert"');
    expect(database).toContain("The database request failed.");
    expect(fieldHtml(database, "admin_email")).not.toContain("The database request failed.");
    expect(fieldHtml(database, "token")).toBe("");
  });

  it("offers Log in on success and does not render the password", () => {
    const html = renderToStaticMarkup(
      <SetupScreen
        step="success"
        values={{ ...readyValues(), adminPassword: "super-secret-password", token: "setup-token" }}
        errors={{}}
        suggestion="super-secret-password"
        needsToken
      />,
    );
    expect(html).toContain(">Log in<");
    expect(html).toContain(`href="${LOGIN_PATH}"`);
    expect(html).not.toContain("super-secret-password");
    expect(html).not.toContain("setup-token");
    const cleared = valuesAfterInstall({
      ...readyValues(),
      adminPassword: "super-secret-password",
    });
    expect(cleared.adminPassword).toBe("");
    expect(cleared.token).toBe("");
  });
});

describe("setup requests", () => {
  it("reads install status and posts the form without storing the password", async () => {
    const session = new Map<string, string>();
    const local: string[] = [];
    let cookie = "";
    vi.stubGlobal("sessionStorage", {
      getItem: (key: string) => session.get(key) ?? null,
      setItem: (key: string, value: string) => {
        session.set(key, value);
      },
      removeItem: (key: string) => {
        session.delete(key);
      },
    });
    vi.stubGlobal("localStorage", {
      setItem: (key: string, value: string) => {
        local.push(`${key}=${value}`);
      },
    });
    vi.stubGlobal("document", {
      get cookie() {
        return cookie;
      },
      set cookie(value: string) {
        cookie = value;
      },
    });

    const calls: { url: string; init?: RequestInit }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        calls.push({ url, init });
        if (init?.method === "POST") {
          return jsonResponse({ installed: true, login_url: "http://127.0.0.1:8080/wp-login.php" }, 201);
        }
        return jsonResponse({ installed: false, needs_token: true });
      }),
    );

    await expect(fetchSetupStatus("http://wp.test")).resolves.toEqual({
      installed: false,
      needsToken: true,
    });
    const values = { ...readyValues(), adminPassword: "super-secret-password" };
    await expect(submitSetup("http://wp.test/", values)).resolves.toEqual({
      loginUrl: "http://127.0.0.1:8080/wp-login.php",
    });
    expect(calls[1]?.url).toBe("http://wp.test/wp-json/wp-rust/v1/setup");
    expect(calls[1]?.init?.method).toBe("POST");
    expect(calls[1]?.init?.body).toBe(JSON.stringify(setupPayload(values)));
    expect(String(calls[1]?.init?.body)).toContain("super-secret-password");
    expect(session.size).toBe(0);
    expect(local).toEqual([]);
    expect(cookie).toBe("");
    expect(suggestPassword(Uint8Array.of(0, 72, 1))).toBe("aab");
  });
});

function readyValues(): SetupValues {
  return {
    ...emptySetupValues(),
    token: "setup-token",
    title: "wp-rust",
    url: "http://127.0.0.1:8080",
    adminUser: "Ada Lovelace",
    adminPassword: "password",
    adminEmail: "admin@example.com",
    discourageSearch: true,
    sampleContent: true,
  };
}

function apiError(code: string, message: string, status: number): WpHttpError {
  const error = new WpHttpError(message, status, { code, message, data: { status } });
  error.code = code;
  return error;
}

function mapped(code: string, message: string, status: number): [string, string] {
  return fieldOf(errorsFromApi(apiError(code, message, status)));
}

function fieldOf(errors: SetupErrors): [string, string] {
  const field = Object.keys(errors).find((key) => key !== "code" && key !== "form");
  if (!field) {
    throw new Error("expected a field error");
  }
  return [field, String(errors[field as keyof SetupErrors])];
}

function fieldHtml(html: string, field: string): string {
  const marker = `data-field="${field}"`;
  const start = html.indexOf(marker);
  if (start < 0) {
    return "";
  }
  const rest = html.slice(start + marker.length);
  const next = rest.indexOf('data-field="');
  return next === -1 ? rest : rest.slice(0, next);
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}
