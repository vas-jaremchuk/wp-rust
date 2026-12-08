import { useEffect, useState } from "react";
import { useDataProvider, type RaRecord } from "react-admin";

/** Every page of a collection, capped at 500 rows. */
export function useCollectedList(
  resource: string,
  sortField: string,
  order: "ASC" | "DESC" = "ASC",
  filter: Record<string, unknown> = {},
  enabled = true,
): { rows: RaRecord[]; error: string | null; ready: boolean } {
  const dataProvider = useDataProvider();
  const [rows, setRows] = useState<RaRecord[]>([]);
  const [error, setError] = useState<string | null>(null);
  // A disabled collection is ready immediately. An enabled one is not, until the
  // first request settles, so a page save cannot run before the parent tree exists.
  const [ready, setReady] = useState(!enabled);
  const filterKey = JSON.stringify(filter);
  useEffect(() => {
    if (!enabled) {
      return;
    }
    let cancelled = false;
    setReady(false);
    const parsed = JSON.parse(filterKey) as Record<string, unknown>;
    (async () => {
      try {
        const collected: RaRecord[] = [];
        let page = 1;
        let total = 0;
        do {
          const result = await dataProvider.getList(resource, {
            pagination: { page, perPage: 100 },
            sort: { field: sortField, order },
            filter: parsed,
          });
          collected.push(...result.data);
          total = result.total ?? collected.length;
          page += 1;
        } while (collected.length < total && page <= 5);
        if (!cancelled) {
          setRows(collected);
          setError(null);
          setReady(true);
        }
      } catch (err) {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : "Could not load.");
          setReady(true);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [dataProvider, resource, sortField, order, filterKey, enabled]);
  return { rows, error, ready };
}
