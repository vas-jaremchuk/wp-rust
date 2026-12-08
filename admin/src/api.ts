const SESSION_KEY = "wp-rust.admin";

export type SessionUser = {
  id: number;
  name: string;
  slug: string;
  roles: string[];
  capabilities: Record<string, boolean>;
};

/** Application password for this tab. Never written to localStorage. */
export type Session = {
  username: string;
  password: string;
  user: SessionUser;
};

export class WpHttpError extends Error {
  status: number;
  body: unknown;
  code?: string;

  constructor(message: string, status: number, body: unknown) {
    super(message);
    this.name = "HttpError";
    this.status = status;
    this.body = body;
  }
}

export function stripHtml(value: string): string {
  return value.replace(/<[^>]*>/g, "").replace(/\s+/g, " ").trim();
}

export function defaultApiBase(): string {
  const configured = import.meta.env.VITE_API_URL;
  if (typeof configured === "string" && configured.trim() !== "") {
    return configured.trim().replace(/\/$/, "");
  }
  if (import.meta.env.DEV) {
    return "http://127.0.0.1:8080";
  }
  return "";
}

function sessionStore(): Storage | null {
  if (typeof sessionStorage === "undefined") {
    return null;
  }
  return sessionStorage;
}

export function readSession(): Session | null {
  const raw = sessionStore()?.getItem(SESSION_KEY);
  if (!raw) {
    return null;
  }
  try {
    const parsed = JSON.parse(raw) as Partial<Session>;
    if (!parsed || typeof parsed.username !== "string" || typeof parsed.password !== "string") {
      return null;
    }
    const user = parsed.user;
    if (!user || typeof user.id !== "number") {
      return null;
    }
    return {
      username: parsed.username,
      password: parsed.password,
      user: {
        id: user.id,
        name: typeof user.name === "string" ? user.name : "",
        slug: typeof user.slug === "string" ? user.slug : "",
        roles: Array.isArray(user.roles) ? user.roles.filter((role) => typeof role === "string") : [],
        capabilities:
          user.capabilities && typeof user.capabilities === "object" ? user.capabilities : {},
      },
    };
  } catch {
    return null;
  }
}

export function writeSession(session: Session): void {
  const store = sessionStore();
  if (!store) {
    throw new WpHttpError("sessionStorage is unavailable.", 500, null);
  }
  store.setItem(SESSION_KEY, JSON.stringify(session));
}

export function clearSession(): void {
  sessionStore()?.removeItem(SESSION_KEY);
}

export function authorizationHeader(): string | null {
  const session = readSession();
  if (!session) {
    return null;
  }
  return `Basic ${encodeBasic(`${session.username}:${session.password}`)}`;
}

export function encodeBasic(value: string): string {
  const bytes = new TextEncoder().encode(value);
  let binary = "";
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary);
}

export function errorFrom(
  response: { status: number; statusText: string },
  json: unknown,
): WpHttpError {
  if (json && typeof json === "object") {
    const body = json as {
      code?: unknown;
      message?: unknown;
      data?: { status?: unknown };
    };
    const rawMessage = typeof body.message === "string" ? body.message : response.statusText;
    const status = typeof body.data?.status === "number" ? body.data.status : response.status;
    const error = new WpHttpError(
      stripHtml(rawMessage) || response.statusText || "Request failed",
      status,
      json,
    );
    if (typeof body.code === "string") {
      error.code = body.code;
    }
    return error;
  }
  const message = typeof json === "string" && json ? stripHtml(json) : response.statusText;
  return new WpHttpError(message || "Request failed", response.status, json);
}

export type SiteIndex = {
  name: string;
  /** Hours east of UTC from `gmt_offset`. Unknown values are 0. */
  gmtOffset: number;
  /** `timezone_string`. Empty when the site uses a manual offset only. */
  timezone: string;
};

export async function fetchSite(base: string): Promise<SiteIndex> {
  const headers: Record<string, string> = { Accept: "application/json" };
  const authorization = authorizationHeader();
  if (authorization) {
    headers.Authorization = authorization;
  }
  const response = await fetch(`${base.replace(/\/$/, "")}/wp-json`, { headers });
  const text = await response.text();
  const json: unknown = text ? parseJson(text) : null;
  if (!response.ok) {
    throw errorFrom(response, json);
  }
  const record = json && typeof json === "object" ? (json as Record<string, unknown>) : {};
  const name = typeof record.name === "string" ? record.name : "";
  const timezone = typeof record.timezone_string === "string" ? record.timezone_string : "";
  return { name, gmtOffset: gmtOffsetHours(record.gmt_offset), timezone };
}

function gmtOffsetHours(value: unknown): number {
  if (typeof value === "number" && Number.isFinite(value)) {
    return value;
  }
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    if (Number.isFinite(parsed)) {
      return parsed;
    }
  }
  return 0;
}

export function parseJson(text: string): unknown {
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return text;
  }
}
