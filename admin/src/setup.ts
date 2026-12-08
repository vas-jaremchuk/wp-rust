import { WpHttpError, errorFrom, parseJson } from "./api";

/** Browser path of the setup wizard. */
export const SETUP_PATH = "/wp-admin/setup";

/** Browser path of the admin login screen. */
export const LOGIN_PATH = "/wp-admin/login";

export type SetupStep = "welcome" | "form" | "success";

export type SetupField =
  | "token"
  | "title"
  | "url"
  | "admin_user"
  | "admin_password"
  | "admin_email"
  | "public"
  | "sample_content";

export type SetupErrors = Partial<Record<SetupField | "form", string>> & {
  code?: string;
};

export type SetupValues = {
  token: string;
  title: string;
  url: string;
  adminUser: string;
  adminPassword: string;
  adminEmail: string;
  /** Checked means `public: false`, matching WordPress's discourage checkbox. */
  discourageSearch: boolean;
  sampleContent: boolean;
};

export type SetupStatus = {
  installed: boolean;
  needsToken: boolean;
};

export type PasswordStrength = {
  label: "Empty" | "Weak" | "Medium" | "Strong";
  hint: string;
};

const PASSWORD_ALPHABET =
  "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*()";

const API_FIELD: Record<string, SetupField> = {
  wp_rust_invalid_setup_token: "token",
  wp_rust_invalid_username: "admin_user",
  wp_rust_invalid_email: "admin_email",
  wp_rust_invalid_password: "admin_password",
  wp_rust_invalid_url: "url",
};

/** Drop the password and token after a successful install so the success screen cannot show them. */
export function valuesAfterInstall(values: SetupValues): SetupValues {
  return { ...values, adminPassword: "", token: "" };
}

export function emptySetupValues(): SetupValues {
  return {
    token: "",
    title: "",
    url: "",
    adminUser: "",
    adminPassword: "",
    adminEmail: "",
    discourageSearch: false,
    sampleContent: false,
  };
}

/** Site URL prefilled from the address the browser used to open the admin. */
export function defaultSiteUrl(): string {
  if (typeof window === "undefined") {
    return "";
  }
  const origin = window.location?.origin;
  if (typeof origin !== "string" || origin === "" || origin === "null") {
    return "";
  }
  return origin;
}

/**
 * Where to send the browser before the admin shell mounts.
 * `null` means the current path can stay.
 */
export function nextAdminLocation(installed: boolean, pathname: string): string | null {
  const path = pathname.replace(/\/+$/, "") || "/";
  const onSetup = path === SETUP_PATH;
  if (!installed) {
    return onSetup ? null : SETUP_PATH;
  }
  return onSetup ? LOGIN_PATH : null;
}

export function passwordStrength(password: string): PasswordStrength {
  const value = phpTrim(password);
  if (value === "") {
    return {
      label: "Empty",
      hint: "Use the suggested password, or type one with mixed case, numbers, and symbols.",
    };
  }
  let classes = 0;
  if (/[a-z]/.test(value)) {
    classes += 1;
  }
  if (/[A-Z]/.test(value)) {
    classes += 1;
  }
  if (/[0-9]/.test(value)) {
    classes += 1;
  }
  if (/[^A-Za-z0-9]/.test(value)) {
    classes += 1;
  }
  if (value.length < 8 || classes < 2) {
    return {
      label: "Weak",
      hint: "Use at least 8 characters and more than one kind (lower, upper, number, symbol).",
    };
  }
  if (value.length < 12 || classes < 3) {
    return {
      label: "Medium",
      hint: "A longer mix of letters, numbers, and symbols is stronger.",
    };
  }
  return {
    label: "Strong",
    hint: "This password looks strong enough for the administrator account.",
  };
}

/** Map random bytes onto the suggestion alphabet. The result is not stored. */
export function suggestPassword(bytes: Uint8Array): string {
  let out = "";
  for (const byte of bytes) {
    out += PASSWORD_ALPHABET[byte % PASSWORD_ALPHABET.length] ?? "";
  }
  return out;
}

export function randomPassword(): string {
  const bytes = new Uint8Array(24);
  crypto.getRandomValues(bytes);
  return suggestPassword(bytes);
}

export function validateSetup(values: SetupValues): SetupErrors {
  const errors: SetupErrors = {};
  if (values.token.trim() === "") {
    errors.token = "Enter the setup token from the server log.";
  }
  const urlError = siteUrlError(values.url);
  if (urlError) {
    errors.url = urlError;
  }
  if (!validateUsername(values.adminUser)) {
    errors.admin_user = "The username is not valid.";
  }
  if (phpTrim(values.adminPassword) === "") {
    errors.admin_password = "The password must not be empty.";
  }
  if (!isEmail(values.adminEmail.trim())) {
    errors.admin_email = "The email address is not valid.";
  }
  return errors;
}

export function hasSetupErrors(errors: SetupErrors): boolean {
  return Object.keys(errors).some((key) => key !== "code" && errors[key as SetupField | "form"]);
}

/** Token problems go back to the welcome step, where that field is. */
export function stepAfterFailure(errors: SetupErrors): SetupStep {
  if (errors.token) {
    return "welcome";
  }
  return "form";
}

export function errorsFromApi(error: WpHttpError): SetupErrors {
  if (error.code === "rest_invalid_param") {
    const field = fieldFromParamMessage(error.message);
    if (field) {
      return { [field]: error.message, code: error.code };
    }
  }
  const field = error.code ? API_FIELD[error.code] : undefined;
  if (field) {
    return { [field]: error.message, code: error.code };
  }
  return { form: error.message || "Setup failed.", code: error.code };
}

export function setupPayload(values: SetupValues): Record<string, string | boolean> {
  return {
    title: values.title,
    url: values.url,
    admin_user: values.adminUser,
    admin_email: values.adminEmail,
    admin_password: values.adminPassword,
    public: !values.discourageSearch,
    sample_content: values.sampleContent,
    token: values.token.trim(),
  };
}

export async function fetchSetupStatus(base: string): Promise<SetupStatus> {
  const response = await fetch(`${trimBase(base)}/wp-json/wp-rust/v1/setup`, {
    cache: "no-store",
    headers: { Accept: "application/json" },
  });
  const text = await response.text();
  const json = text ? parseJson(text) : null;
  if (!response.ok) {
    throw errorFrom(response, json);
  }
  if (!json || typeof json !== "object" || typeof (json as { installed?: unknown }).installed !== "boolean") {
    throw new WpHttpError("Setup status did not say whether the site is installed.", response.status, json);
  }
  const body = json as { installed: boolean; needs_token?: unknown };
  return { installed: body.installed, needsToken: body.needs_token === true };
}

/**
 * POST the install. The password is sent once in this body and is not written
 * to localStorage, sessionStorage, or a cookie.
 */
export async function submitSetup(base: string, values: SetupValues): Promise<{ loginUrl: string }> {
  const response = await fetch(`${trimBase(base)}/wp-json/wp-rust/v1/setup`, {
    method: "POST",
    cache: "no-store",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
    },
    body: JSON.stringify(setupPayload(values)),
  });
  const text = await response.text();
  const json = text ? parseJson(text) : null;
  if (!response.ok) {
    throw errorFrom(response, json);
  }
  const loginUrl =
    json && typeof json === "object" && "login_url" in json && typeof (json as { login_url: unknown }).login_url === "string"
      ? (json as { login_url: string }).login_url
      : "";
  return { loginUrl };
}

function trimBase(base: string): string {
  return base.replace(/\/$/, "");
}

function fieldFromParamMessage(message: string): SetupField | null {
  const match =
    /^(title|url|admin_user|admin_email|admin_password|public|sample_content|token) must be a (?:string|boolean)$/.exec(
      message,
    );
  if (!match) {
    return null;
  }
  return match[1] as SetupField;
}

function siteUrlError(raw: string): string | null {
  const trimmed = raw.trim();
  const schemeEnd = trimmed.indexOf("://");
  if (schemeEnd < 0) {
    return "The site URL must start with http:// or https://.";
  }
  const scheme = trimmed.slice(0, schemeEnd);
  if (scheme.toLowerCase() !== "http" && scheme.toLowerCase() !== "https") {
    return "The site URL must start with http:// or https://.";
  }
  const body = trimmed.slice(schemeEnd + 3).replace(/\/+$/, "");
  if (body === "") {
    return "The site URL must start with http:// or https://.";
  }
  const url = `${scheme.toLowerCase()}://${body}`;
  // The installer measures bytes (`url.len()`), not UTF-16 code units.
  if (new TextEncoder().encode(url).length > 100) {
    return "The site URL is too long.";
  }
  return null;
}

/** Strict `sanitize_user`: ASCII letters, digits, space, and `_ . - @`. */
export function sanitizeUser(raw: string): string {
  let filtered = "";
  for (const ch of raw) {
    if (isAsciiAlnum(ch) || ch === " " || ch === "_" || ch === "." || ch === "-" || ch === "@") {
      filtered += ch;
    }
  }
  let collapsed = "";
  let pendingSpace = false;
  for (const ch of filtered.trim()) {
    if (ch === " ") {
      pendingSpace = collapsed.length > 0;
    } else {
      if (pendingSpace) {
        collapsed += " ";
      }
      pendingSpace = false;
      collapsed += ch;
    }
  }
  return collapsed;
}

/**
 * `validate_username`, then the installer's length and nicename checks.
 * Strict sanitize must leave the name unchanged, `"0"` is empty, the login
 * is at most 60 characters, and `sanitize_title` of the first 50 characters
 * must be a nicename.
 */
export function validateUsername(username: string): boolean {
  const sanitized = sanitizeUser(username);
  if (sanitized === "" || sanitized === "0" || sanitized !== username) {
    return false;
  }
  if ([...sanitized].length > 60) {
    return false;
  }
  const nicename = sanitizeTitle([...sanitized].slice(0, 50).join(""));
  return nicename !== "" && [...nicename].length <= 50;
}

/** ASCII `sanitize_title`: lowercase, dots and spaces become dashes, other characters drop. */
function sanitizeTitle(value: string): string {
  let out = "";
  let dash = false;
  for (const ch of value.toLowerCase()) {
    if (isAsciiAlnum(ch) || ch === "_" || ch === "%") {
      if (dash && out.length > 0) {
        out += "-";
      }
      dash = false;
      out += ch;
    } else if (ch === "." || ch === "-" || isUnicodeSpace(ch)) {
      dash = true;
    }
  }
  return out;
}

function isUnicodeSpace(ch: string): boolean {
  return ch.length === 1 && /\s/u.test(ch);
}

function isAsciiAlnum(ch: string): boolean {
  return ch.length === 1 && /[A-Za-z0-9]/.test(ch);
}

function phpTrim(value: string): string {
  let start = 0;
  let end = value.length;
  while (start < end && isPhpTrimChar(value[start] ?? "")) {
    start += 1;
  }
  while (end > start && isPhpTrimChar(value[end - 1] ?? "")) {
    end -= 1;
  }
  return value.slice(start, end);
}

function isPhpTrimChar(ch: string): boolean {
  return ch === " " || ch === "\t" || ch === "\n" || ch === "\r" || ch === "\u000b" || ch === "\0";
}

/** WordPress `is_email` as implemented for the installer. */
function isEmail(email: string): boolean {
  const bytes = new TextEncoder().encode(email);
  if (bytes.length < 6) {
    return false;
  }
  let at = -1;
  for (let index = 1; index < bytes.length; index += 1) {
    if (bytes[index] === 0x40) {
      at = index;
      break;
    }
  }
  if (at < 0) {
    return false;
  }
  const local = bytes.subarray(0, at);
  const domain = bytes.subarray(at + 1);
  if (local.length === 0 || !everyByte(local, isLocalByte)) {
    return false;
  }
  if (domain.length === 0 || hasDotDot(domain)) {
    return false;
  }
  if (trimChanged(domain, (byte) => isPhpTrimByte(byte) || byte === 0x2e)) {
    return false;
  }
  const labels = domainLabels(domain);
  if (labels.length < 2) {
    return false;
  }
  return labels.every((label) => isDomainLabel(label));
}

function everyByte(bytes: Uint8Array, test: (byte: number) => boolean): boolean {
  for (const byte of bytes) {
    if (!test(byte)) {
      return false;
    }
  }
  return true;
}

function isLocalByte(byte: number): boolean {
  if (isAsciiAlnumByte(byte)) {
    return true;
  }
  return "!#$%&'*+/=?^_`{|}~.-".includes(String.fromCharCode(byte));
}

function isAsciiAlnumByte(byte: number): boolean {
  return (
    (byte >= 0x30 && byte <= 0x39) || (byte >= 0x41 && byte <= 0x5a) || (byte >= 0x61 && byte <= 0x7a)
  );
}

function isPhpTrimByte(byte: number): boolean {
  return byte === 0x20 || byte === 0x09 || byte === 0x0a || byte === 0x0d || byte === 0x0b || byte === 0x00;
}

function hasDotDot(bytes: Uint8Array): boolean {
  for (let index = 0; index < bytes.length - 1; index += 1) {
    if (bytes[index] === 0x2e && bytes[index + 1] === 0x2e) {
      return true;
    }
  }
  return false;
}

function trimChanged(bytes: Uint8Array, mask: (byte: number) => boolean): boolean {
  let start = 0;
  while (start < bytes.length && mask(bytes[start] ?? 0)) {
    start += 1;
  }
  let end = bytes.length;
  while (end > start && mask(bytes[end - 1] ?? 0)) {
    end -= 1;
  }
  return start !== 0 || end !== bytes.length;
}

function domainLabels(domain: Uint8Array): Uint8Array[] {
  const labels: Uint8Array[] = [];
  let start = 0;
  for (let index = 0; index <= domain.length; index += 1) {
    if (index === domain.length || domain[index] === 0x2e) {
      labels.push(domain.subarray(start, index));
      start = index + 1;
    }
  }
  return labels;
}

function isDomainLabel(label: Uint8Array): boolean {
  if (label.length === 0 || trimChanged(label, (byte) => isPhpTrimByte(byte) || byte === 0x2d)) {
    return false;
  }
  return everyByte(label, (byte) => isAsciiAlnumByte(byte) || byte === 0x2d);
}
