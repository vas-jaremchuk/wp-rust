import type {
  CreateParams,
  DataProvider,
  DeleteManyParams,
  DeleteParams,
  GetListParams,
  GetManyParams,
  GetManyReferenceParams,
  GetOneParams,
  Identifier,
  RaRecord,
  UpdateManyParams,
  UpdateParams,
} from "react-admin";
import { WpHttpError, authorizationHeader, errorFrom, parseJson } from "./api";

const PAGE_SIZE = 100;

/**
 * WordPress `wp/v2` data provider.
 *
 * `getList` sends `page`, `per_page`, `orderby`, `order`, `search`, and the
 * remaining filter fields. The total is `X-WP-Total`. Posts and pages use
 * `context=edit`. `update` is `POST`. `delete` trashes unless `meta.force`
 * is true, which sends `force=true`. A forced delete returns `previous`.
 */
export function createDataProvider(apiBase: string): DataProvider {
  const base = apiBase.replace(/\/$/, "");

  const getList = async (resource: string, params: GetListParams) => {
    const query = listQuery(resource, params);
    const { json, headers } = await request("GET", collectionUrl(base, resource, query));
    if (!Array.isArray(json)) {
      throw new WpHttpError("Expected a list.", 500, json);
    }
    const totalHeader = headers.get("X-WP-Total");
    const total = totalHeader === null ? json.length : Number(totalHeader);
    if (!Number.isFinite(total)) {
      throw new WpHttpError("X-WP-Total is not a number.", 500, json);
    }
    return { data: json as RaRecord[], total };
  };

  return {
    getList,
    getOne: async (resource, params: GetOneParams) => {
      const query = new URLSearchParams();
      applyContext(resource, query, params.id);
      const { json } = await request("GET", itemUrl(base, resource, params.id, query));
      return { data: json as RaRecord };
    },
    getMany: async (resource, params: GetManyParams) => {
      const ids = params.ids.map((id) => String(id)).filter((id) => id !== "");
      if (ids.length === 0) {
        return { data: [] };
      }
      const records: RaRecord[] = [];
      for (let index = 0; index < ids.length; index += PAGE_SIZE) {
        const chunk = ids.slice(index, index + PAGE_SIZE);
        const query = new URLSearchParams();
        applyContext(resource, query);
        query.set("include", chunk.join(","));
        query.set("per_page", String(chunk.length));
        query.set("orderby", "include");
        query.set("order", "asc");
        const { json } = await request("GET", collectionUrl(base, resource, query));
        if (!Array.isArray(json)) {
          throw new WpHttpError("Expected a list.", 500, json);
        }
        records.push(...(json as RaRecord[]));
      }
      return { data: records };
    },
    getManyReference: async (resource, params: GetManyReferenceParams) =>
      getList(resource, {
        pagination: params.pagination,
        sort: params.sort,
        filter: { ...params.filter, [params.target]: params.id },
        meta: params.meta,
      }),
    create: async (resource, params: CreateParams) => {
      const { json } = await request("POST", collectionUrl(base, resource), params.data);
      return { data: json as RaRecord };
    },
    update: async (resource, params: UpdateParams) => {
      const { json } = await request("POST", itemUrl(base, resource, params.id), params.data);
      return { data: json as RaRecord };
    },
    updateMany: async (resource, params: UpdateManyParams) => {
      await Promise.all(
        params.ids.map((id) => request("POST", itemUrl(base, resource, id), params.data)),
      );
      return { data: params.ids };
    },
    delete: async (resource, params: DeleteParams) => {
      const { json } = await request("DELETE", deleteUrl(base, resource, params));
      return { data: recordFromDelete(json) };
    },
    deleteMany: async (resource, params: DeleteManyParams) => {
      await Promise.all(
        params.ids.map((id) =>
          request("DELETE", deleteUrl(base, resource, { id, meta: params.meta })),
        ),
      );
      return { data: params.ids };
    },
  } as DataProvider;
}

function listQuery(resource: string, params: GetListParams): URLSearchParams {
  const query = new URLSearchParams();
  applyContext(resource, query);
  appendFilters(query, params.filter);
  query.set("page", String(params.pagination?.page ?? 1));
  query.set("per_page", String(params.pagination?.perPage ?? 10));
  query.set("orderby", params.sort?.field ?? "date");
  query.set("order", (params.sort?.order ?? "DESC").toLowerCase());
  return query;
}

function applyContext(resource: string, query: URLSearchParams, id?: Identifier): void {
  if (resource === "posts" || resource === "pages" || (resource === "users" && String(id) === "me")) {
    query.set("context", "edit");
  }
}

function appendFilters(query: URLSearchParams, filter: GetListParams["filter"]): void {
  if (!filter || typeof filter !== "object") {
    return;
  }
  for (const [key, value] of Object.entries(filter as Record<string, unknown>)) {
    appendValue(query, key === "q" ? "search" : key, value);
  }
}

function appendValue(query: URLSearchParams, name: string, value: unknown): void {
  if (value === undefined || value === null || value === "") {
    return;
  }
  if (Array.isArray(value)) {
    const parts = value.filter((item) => item !== undefined && item !== null && item !== "");
    if (parts.length > 0) {
      query.set(name, parts.join(","));
    }
    return;
  }
  if (typeof value === "boolean") {
    query.set(name, value ? "true" : "false");
    return;
  }
  if (typeof value === "number" || typeof value === "string") {
    query.set(name, String(value));
  }
}

function collectionUrl(base: string, resource: string, query?: URLSearchParams): string {
  const path = `${base}/wp-json/wp/v2/${resource}`;
  const text = query?.toString();
  return text ? `${path}?${text}` : path;
}

function itemUrl(
  base: string,
  resource: string,
  id: Identifier,
  query?: URLSearchParams,
): string {
  const path = `${base}/wp-json/wp/v2/${resource}/${encodeURIComponent(String(id))}`;
  const text = query?.toString();
  return text ? `${path}?${text}` : path;
}

function deleteUrl(
  base: string,
  resource: string,
  params: { id: Identifier; meta?: { force?: boolean } },
): string {
  const query = new URLSearchParams();
  if (params.meta?.force === true) {
    query.set("force", "true");
  }
  return itemUrl(base, resource, params.id, query);
}

function recordFromDelete(json: unknown): RaRecord {
  if (json && typeof json === "object" && "previous" in json) {
    const previous = (json as { previous?: unknown }).previous;
    if (previous && typeof previous === "object") {
      return previous as RaRecord;
    }
  }
  return json as RaRecord;
}

async function request(
  method: string,
  url: string,
  body?: unknown,
): Promise<{ json: unknown; headers: Headers; status: number }> {
  const headers: Record<string, string> = { Accept: "application/json" };
  const authorization = authorizationHeader();
  if (authorization) {
    headers.Authorization = authorization;
  }
  let payload: string | undefined;
  if (body !== undefined) {
    headers["Content-Type"] = "application/json";
    payload = JSON.stringify(body);
  }
  let response: Response;
  try {
    response = await fetch(url, { method, headers, body: payload });
  } catch (err) {
    const message = err instanceof Error ? err.message : "Network error";
    throw new WpHttpError(message, 0, null);
  }
  const text = await response.text();
  const json = text ? parseJson(text) : null;
  if (!response.ok) {
    throw errorFrom(response, json);
  }
  return { json, headers: response.headers, status: response.status };
}
