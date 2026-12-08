import { useCallback, useEffect, useState } from "react";
import { Title, useDataProvider, useNotify } from "react-admin";
import { readSession } from "./api";
import {
  canManageTerms,
  displayTerms,
  emptyTermForm,
  formFromTerm,
  parentChoices,
  parentCreatesCycle,
  readTerm,
  termLabels,
  termWriteBody,
  type TermDisplay,
  type TermForm,
  type TermKind,
  type TermNode,
} from "./termModel";

export function CategoryList() {
  return <TermScreen kind="categories" />;
}

export function TagList() {
  return <TermScreen kind="tags" />;
}

function TermScreen({ kind }: { kind: TermKind }) {
  const dataProvider = useDataProvider();
  const notify = useNotify();
  const hierarchical = kind === "categories";
  const canManage = canManageTerms(readSession()?.user.capabilities);
  const [terms, setTerms] = useState<TermNode[]>([]);
  const [form, setForm] = useState<TermForm>(emptyTermForm());
  const [editingId, setEditingId] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const [ready, setReady] = useState(false);

  const load = useCallback(async () => {
    const collected: TermNode[] = [];
    let page = 1;
    let total = 0;
    do {
      const result = await dataProvider.getList(kind, {
        pagination: { page, perPage: 100 },
        sort: { field: "name", order: "ASC" },
        filter: {},
      });
      for (const record of result.data) {
        const term = readTerm(record);
        if (term) {
          collected.push(term);
        }
      }
      total = result.total ?? collected.length;
      page += 1;
    } while (collected.length < total && page <= 5);
    setTerms(collected);
    setReady(true);
  }, [dataProvider, kind]);

  useEffect(() => {
    let cancelled = false;
    load().catch((err: unknown) => {
      if (!cancelled) {
        setError(err instanceof Error ? err.message : "Could not load terms.");
        setReady(true);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [load]);

  const submit = async () => {
    if (editingId !== null && hierarchical && parentCreatesCycle(terms, editingId, form.parent)) {
      setError("A category cannot be its own ancestor.");
      return;
    }
    const body = termWriteBody(form, hierarchical);
    if (typeof body === "string") {
      setError(body);
      return;
    }
    setPending(true);
    setError(null);
    try {
      if (editingId === null) {
        await dataProvider.create(kind, { data: body });
        notify(hierarchical ? "Category created." : "Tag created.");
      } else {
        await dataProvider.update(kind, { id: editingId, data: body, previousData: { id: editingId } });
        notify(hierarchical ? "Category updated." : "Tag updated.");
      }
      setForm(emptyTermForm());
      setEditingId(null);
      await load();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : "Could not save.");
    } finally {
      setPending(false);
    }
  };

  const remove = async (id: number) => {
    const term = terms.find((item) => item.id === id);
    const name = term?.name ?? "this item";
    if (typeof window !== "undefined" && !window.confirm(`Delete “${name}” permanently?`)) {
      return;
    }
    setPending(true);
    setError(null);
    try {
      await dataProvider.delete(kind, { id, previousData: { id }, meta: { force: true } });
      if (editingId === id) {
        setEditingId(null);
        setForm(emptyTermForm());
      }
      notify(hierarchical ? "Category deleted." : "Tag deleted.");
      await load();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : "Could not delete.");
    } finally {
      setPending(false);
    }
  };

  return (
    <>
      <Title title={hierarchical ? "Categories" : "Tags"} />
      <TermScreenView
      kind={kind}
      rows={displayTerms(terms)}
      choices={hierarchical ? parentChoices(terms, editingId) : []}
      form={form}
      editingId={editingId}
      canManage={canManage}
      error={error}
      pending={pending}
      ready={ready}
      onForm={setForm}
      onSubmit={() => {
        void submit();
      }}
      onEdit={(id) => {
        const term = terms.find((item) => item.id === id);
        if (!term) {
          return;
        }
        setEditingId(id);
        setForm(formFromTerm(term));
        setError(null);
      }}
      onDelete={(id) => {
        void remove(id);
      }}
      onCancel={() => {
        setEditingId(null);
        setForm(emptyTermForm());
        setError(null);
      }}
    />
    </>
  );
}

export function TermScreenView({
  kind,
  rows,
  choices,
  form,
  editingId,
  canManage,
  error,
  pending,
  ready,
  onForm,
  onSubmit,
  onEdit,
  onDelete,
  onCancel,
}: {
  kind: TermKind;
  rows: TermDisplay[];
  choices: { id: number; label: string }[];
  form: TermForm;
  editingId: number | null;
  canManage: boolean;
  error: string | null;
  pending: boolean;
  ready: boolean;
  onForm: (form: TermForm) => void;
  onSubmit: () => void;
  onEdit: (id: number) => void;
  onDelete: (id: number) => void;
  onCancel: () => void;
}) {
  const labels = termLabels(kind);
  const hierarchical = kind === "categories";
  const editing = editingId !== null;
  return (
    <div className="term-screen">
      <h1>{hierarchical ? "Categories" : "Tags"}</h1>
      {error ? <p className="login-error">{error}</p> : null}
      <div className="term-layout">
        {canManage ? (
          <form
            className="term-form"
            onSubmit={(event) => {
              event.preventDefault();
              onSubmit();
            }}
          >
            <h2>{editing ? `Edit ${labels.singular}` : labels.add}</h2>
            <label>
              Name
              <input
                value={form.name}
                onChange={(event) => onForm({ ...form, name: event.target.value })}
                required
              />
            </label>
            <label>
              Slug
              <input
                value={form.slug}
                onChange={(event) => onForm({ ...form, slug: event.target.value })}
              />
            </label>
            {hierarchical ? (
              <label>
                Parent Category
                <select
                  value={String(form.parent)}
                  onChange={(event) => onForm({ ...form, parent: Number(event.target.value) })}
                >
                  <option value="0">None</option>
                  {choices.map((choice) => (
                    <option key={choice.id} value={choice.id}>
                      {choice.label}
                    </option>
                  ))}
                </select>
              </label>
            ) : null}
            <label>
              Description
              <textarea
                value={form.description}
                onChange={(event) => onForm({ ...form, description: event.target.value })}
                rows={4}
              />
            </label>
            <div className="post-actions">
              <button type="submit" className="is-primary" disabled={pending}>
                {editing ? labels.update : labels.add}
              </button>
              {editing ? (
                <button type="button" onClick={onCancel}>
                  Cancel
                </button>
              ) : null}
            </div>
          </form>
        ) : null}
        <div className="term-list">
          {!ready ? <p>Loading…</p> : null}
          <table>
            <thead>
              <tr>
                <th>Name</th>
                <th>Description</th>
                <th>Slug</th>
                <th>Count</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => (
                <tr key={row.id}>
                  <td>
                    <span style={{ paddingLeft: `${row.depth * 16}px` }}>
                      {"— ".repeat(row.depth)}
                      {row.name}
                    </span>
                    {canManage ? (
                      <span className="row-actions">
                        <button type="button" onClick={() => onEdit(row.id)}>
                          Edit
                        </button>
                        <button type="button" onClick={() => onDelete(row.id)}>
                          Delete
                        </button>
                      </span>
                    ) : null}
                  </td>
                  <td>{row.description}</td>
                  <td>{row.slug}</td>
                  <td>{row.count}</td>
                </tr>
              ))}
            </tbody>
          </table>
          {ready && rows.length === 0 ? <p className="post-muted">No {kind} yet.</p> : null}
        </div>
      </div>
    </div>
  );
}
