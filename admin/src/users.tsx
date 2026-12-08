import { useEffect, useState } from "react";
import { Title, useDataProvider, type RaRecord } from "react-admin";
import { readSession } from "./api";
import { postCountParams, userTableRow, usersListParams, type UserRow } from "./userModel";

export function UserList() {
  const dataProvider = useDataProvider();
  const listUsers = readSession()?.user.capabilities.list_users === true;
  const [rows, setRows] = useState<UserRow[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [ready, setReady] = useState(false);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const caps = readSession()?.user.capabilities;
        const records: RaRecord[] = [];
        let page = 1;
        let total = 0;
        do {
          const list = await dataProvider.getList("users", usersListParams(caps, page));
          records.push(...list.data);
          total = list.total ?? records.length;
          page += 1;
        } while (records.length < total && page <= 5);
        const counted = await Promise.all(
          records.map(async (record) => {
            const id = typeof record.id === "number" ? record.id : Number(record.id);
            let posts: number | null = null;
            if (Number.isFinite(id)) {
              const published = await dataProvider.getList("posts", postCountParams(id));
              posts = published.total ?? 0;
            }
            return userTableRow(record, posts);
          }),
        );
        if (!cancelled) {
          setRows(counted.filter((row): row is UserRow => row !== null));
          setReady(true);
        }
      } catch (err: unknown) {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : "Could not load users.");
          setReady(true);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [dataProvider, listUsers]);

  return (
    <>
      <Title title="Users" />
      <UserTable rows={rows} error={error} ready={ready} editContext={listUsers} />
    </>
  );
}

export function UserTable({
  rows,
  error,
  ready,
  editContext,
}: {
  rows: UserRow[];
  error: string | null;
  ready: boolean;
  editContext: boolean;
}) {
  return (
    <div className="user-screen">
      <h1>Users</h1>
      {editContext ? null : (
        <p className="post-muted">Names you can see. Email and role need permission to list users.</p>
      )}
      {error ? <p className="login-error">{error}</p> : null}
      {!ready ? <p>Loading…</p> : null}
      <table>
        <thead>
          <tr>
            <th>Name</th>
            <th>Username</th>
            <th>Email</th>
            <th>Role</th>
            <th>Posts</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={row.id}>
              <td>{row.name}</td>
              <td>{row.username}</td>
              <td>{row.email}</td>
              <td>{row.role}</td>
              <td>{row.posts === null ? "" : row.posts}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {ready && rows.length === 0 && !error ? <p className="post-muted">No users yet.</p> : null}
    </div>
  );
}
