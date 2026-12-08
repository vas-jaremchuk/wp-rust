import { useEffect, useState } from "react";
import { useDataProvider, type RaRecord } from "react-admin";

/** Every page of a collection, capped at 500 rows. */
export function useCollectedList(
  resource: string,
  sortField: string,
  order: "ASC" | "DESC" = "ASC",
): { rows: RaRecord[]; error: string | null } {
  const dataProvider = useDataProvider();
  const [rows, setRows] = useState<RaRecord[]>([]);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const collected: RaRecord[] = [];
        let page = 1;
        let total = 0;
        do {
          const result = await dataProvider.getList(resource, {
            pagination: { page, perPage: 100 },
            sort: { field: sortField, order },
            filter: {},
          });
          collected.push(...result.data);
          total = result.total ?? collected.length;
          page += 1;
        } while (collected.length < total && page <= 5);
        if (!cancelled) {
          setRows(collected);
          setError(null);
        }
      } catch (err) {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : "Could not load.");
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [dataProvider, resource, sortField, order]);
  return { rows, error };
}
