import { useEffect, useState } from "react";
import { Title, useDataProvider } from "react-admin";
import { Link } from "react-router-dom";
import { fetchSite } from "./api";
import { apiBase } from "./config";

type Counts = {
  posts: number;
  pages: number;
  drafts: number;
};

export function Dashboard() {
  const dataProvider = useDataProvider();
  const [site, setSite] = useState("");
  const [counts, setCounts] = useState<Counts | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const list = (resource: string, status: string) =>
      dataProvider.getList(resource, {
        pagination: { page: 1, perPage: 1 },
        sort: { field: "date", order: "DESC" },
        filter: { status },
      });
    Promise.all([
      fetchSite(apiBase),
      list("posts", "publish"),
      list("pages", "publish"),
      list("posts", "draft"),
    ])
      .then(([info, posts, pages, drafts]) => {
        if (cancelled) {
          return;
        }
        setSite(info.name || "WordPress");
        setCounts({
          posts: posts.total ?? 0,
          pages: pages.total ?? 0,
          drafts: drafts.total ?? 0,
        });
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : "Could not load the dashboard.");
        }
      });
    return () => {
      cancelled = true;
    };
  }, [dataProvider]);

  return (
    <div className="dashboard">
      <Title title="Dashboard" />
      <h1>{site || "Dashboard"}</h1>
      <section className="glance">
        <h2>At a Glance</h2>
        {error ? (
          <p className="login-error">{error}</p>
        ) : counts ? (
          <ul>
            <li>
              <Link to="/posts">{counts.posts} Posts</Link>
            </li>
            <li>
              <Link to="/pages">{counts.pages} Pages</Link>
            </li>
            <li>
              <Link to="/posts">{counts.drafts} Drafts</Link>
            </li>
          </ul>
        ) : (
          <p>Loading…</p>
        )}
      </section>
    </div>
  );
}
