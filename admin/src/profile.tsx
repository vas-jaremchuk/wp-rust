import { useCallback, useEffect, useState } from "react";
import { Title, useGetOne, useNotify } from "react-admin";
import { authorizationHeader, errorFrom, parseJson } from "./api";
import { apiBase } from "./config";
import {
  applicationPasswordsUrl,
  lastUsedLabel,
  parseApplicationPasswords,
  type AppPassword,
} from "./profileModel";

type ProfileRecord = {
  id: number;
  name?: string;
  slug?: string;
  username?: string;
  email?: string;
  roles?: string[];
};

export function Profile() {
  const notify = useNotify();
  const { data: record, isPending, error } = useGetOne("users", { id: "me" });
  const profile = record as ProfileRecord | undefined;
  const [passwords, setPasswords] = useState<AppPassword[]>([]);
  const [passwordError, setPasswordError] = useState<string | null>(null);
  const [pendingUuid, setPendingUuid] = useState<string | null>(null);

  const loadPasswords = useCallback(async () => {
    const response = await fetch(applicationPasswordsUrl(apiBase), {
      headers: authHeaders(),
    });
    const text = await response.text();
    const json = text ? parseJson(text) : null;
    if (!response.ok) {
      throw errorFrom(response, json);
    }
    setPasswords(parseApplicationPasswords(json));
    setPasswordError(null);
  }, []);

  useEffect(() => {
    let cancelled = false;
    loadPasswords().catch((err: unknown) => {
      if (!cancelled) {
        setPasswordError(err instanceof Error ? err.message : "Could not load application passwords.");
      }
    });
    return () => {
      cancelled = true;
    };
  }, [loadPasswords]);

  const revoke = async (uuid: string) => {
    if (typeof window !== "undefined" && !window.confirm("Revoke this application password?")) {
      return;
    }
    setPendingUuid(uuid);
    try {
      const response = await fetch(applicationPasswordsUrl(apiBase, uuid), {
        method: "DELETE",
        headers: authHeaders(),
      });
      const text = await response.text();
      const json = text ? parseJson(text) : null;
      if (!response.ok) {
        throw errorFrom(response, json);
      }
      notify("Application password revoked.");
      await loadPasswords();
    } catch (err: unknown) {
      setPasswordError(err instanceof Error ? err.message : "Could not revoke.");
    } finally {
      setPendingUuid(null);
    }
  };

  return (
    <>
      <Title title="Profile" />
      <ProfileView
      profile={profile}
      loading={isPending}
      error={error ? error.message : null}
      passwords={passwords}
      passwordError={passwordError}
      pendingUuid={pendingUuid}
      onRevoke={(uuid) => {
        void revoke(uuid);
      }}
    />
    </>
  );
}

function authHeaders(): Record<string, string> {
  const headers: Record<string, string> = { Accept: "application/json" };
  const authorization = authorizationHeader();
  if (authorization) {
    headers.Authorization = authorization;
  }
  return headers;
}

export function ProfileView({
  profile,
  loading,
  error,
  passwords,
  passwordError,
  pendingUuid,
  onRevoke,
}: {
  profile?: ProfileRecord;
  loading: boolean;
  error: string | null;
  passwords: AppPassword[];
  passwordError: string | null;
  pendingUuid: string | null;
  onRevoke: (uuid: string) => void;
}) {
  const roles = Array.isArray(profile?.roles) ? profile.roles.join(", ") : "";
  return (
    <div className="glance profile">
      <h1>Profile</h1>
      {loading ? <p>Loading…</p> : null}
      {error ? <p className="login-error">{error}</p> : null}
      {profile ? (
        <dl>
          <dt>Name</dt>
          <dd>{profile.name}</dd>
          <dt>Username</dt>
          <dd>{profile.username || profile.slug}</dd>
          {profile.email ? (
            <>
              <dt>Email</dt>
              <dd>{profile.email}</dd>
            </>
          ) : null}
          <dt>Roles</dt>
          <dd>{roles}</dd>
        </dl>
      ) : null}
      <h2>Application passwords</h2>
      <p className="post-muted">Sessions created when you sign in to wp-rust.</p>
      {passwordError ? <p className="login-error">{passwordError}</p> : null}
      <table>
        <thead>
          <tr>
            <th>Name</th>
            <th>Created</th>
            <th>Last used</th>
            <th></th>
          </tr>
        </thead>
        <tbody>
          {passwords.map((row) => (
            <tr key={row.uuid}>
              <td>{row.name}</td>
              <td>{row.created}</td>
              <td>{lastUsedLabel(row.lastUsed)}</td>
              <td>
                <button
                  type="button"
                  onClick={() => onRevoke(row.uuid)}
                  disabled={pendingUuid === row.uuid}
                >
                  Revoke
                </button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {passwords.length === 0 && !passwordError ? (
        <p className="post-muted">No application passwords.</p>
      ) : null}
    </div>
  );
}
