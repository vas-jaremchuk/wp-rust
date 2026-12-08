import type { AuthProvider } from "react-admin";
import {
  type SessionUser,
  WpHttpError,
  authorizationHeader,
  clearSession,
  errorFrom,
  parseJson,
  readSession,
  writeSession,
} from "./api";

type LoginParams = {
  username?: string;
  password?: string;
};

export function createAuthProvider(apiBase: string): AuthProvider {
  const base = apiBase.replace(/\/$/, "");

  return {
    login: async (params: LoginParams) => {
      const username = params.username?.trim() ?? "";
      const password = params.password ?? "";
      const response = await fetch(`${base}/wp-json/wp-rust/v1/login`, {
        method: "POST",
        headers: {
          Accept: "application/json",
          "Content-Type": "application/json",
        },
        body: JSON.stringify({ username, password }),
      });
      const text = await response.text();
      const json = text ? parseJson(text) : null;
      if (!response.ok) {
        throw errorFrom(response, json);
      }
      const session = sessionFromLogin(username, json);
      if (!session) {
        throw new WpHttpError("Login did not return an application password.", response.status, json);
      }
      writeSession(session);
    },
    logout: async () => {
      const authorization = authorizationHeader();
      try {
        if (authorization) {
          await fetch(`${base}/wp-json/wp-rust/v1/logout`, {
            method: "POST",
            headers: { Authorization: authorization },
          });
        }
      } finally {
        clearSession();
      }
    },
    checkAuth: async () => {
      if (!readSession()) {
        throw new Error("Login required");
      }
    },
    checkError: async (error: unknown) => {
      const status =
        error && typeof error === "object" && "status" in error
          ? Number((error as { status: unknown }).status)
          : 0;
      if (status === 401) {
        clearSession();
        throw error;
      }
    },
    getIdentity: async () => {
      const session = readSession();
      if (!session) {
        throw new Error("Login required");
      }
      return { id: session.user.id, fullName: session.user.name };
    },
    getPermissions: async () => readSession()?.user.roles ?? [],
  };
}

function sessionFromLogin(
  username: string,
  json: unknown,
): { username: string; password: string; user: SessionUser } | null {
  if (!json || typeof json !== "object" || !username) {
    return null;
  }
  const body = json as {
    user?: {
      id?: unknown;
      name?: unknown;
      slug?: unknown;
      roles?: unknown;
      capabilities?: unknown;
    };
    app_password?: { password?: unknown };
  };
  const password = body.app_password?.password;
  const user = body.user;
  if (typeof password !== "string" || password === "" || !user || typeof user.id !== "number") {
    return null;
  }
  const capabilities =
    user.capabilities && typeof user.capabilities === "object"
      ? (user.capabilities as Record<string, boolean>)
      : {};
  return {
    username,
    password,
    user: {
      id: user.id,
      name: typeof user.name === "string" ? user.name : "",
      slug: typeof user.slug === "string" ? user.slug : "",
      roles: Array.isArray(user.roles) ? user.roles.filter((role) => typeof role === "string") : [],
      capabilities,
    },
  };
}
