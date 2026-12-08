import { useState } from "react";
import {
  Button,
  Confirm,
  Create,
  Datagrid,
  DateField,
  DeleteButton,
  Edit,
  FunctionField,
  List,
  SaveButton,
  SelectInput,
  SimpleForm,
  TextField,
  TextInput,
  Toolbar,
  useDataProvider,
  useListContext,
  useNotify,
  useRecordContext,
  useRefresh,
  useResourceContext,
  useUnselectAll,
  type Identifier,
} from "react-admin";
import { contentLabel, postWriteBody, rawText } from "./writeBody";

const STATUSES = [
  { id: "any", name: "All" },
  { id: "publish", name: "Published" },
  { id: "draft", name: "Draft" },
  { id: "pending", name: "Pending" },
  { id: "private", name: "Private" },
  { id: "future", name: "Scheduled" },
  { id: "trash", name: "Trash" },
];

const EDIT_STATUSES = STATUSES.filter((status) => status.id !== "any");

const filters = [
  <TextInput key="search" source="search" label="Search" alwaysOn />,
  <SelectInput key="status" source="status" label="Status" choices={STATUSES} alwaysOn />,
];

export function ContentList({ kind }: { kind: "posts" | "pages" }) {
  return (
    <List
      resource={kind}
      filters={filters}
      filterDefaultValues={{ status: "any" }}
      sort={{ field: "date", order: "DESC" }}
      exporter={false}
    >
      <Datagrid rowClick="edit" bulkActionButtons={<ContentBulkDelete />}>
        <TextField source="id" />
        <FunctionField label="Title" sortBy="title" render={(record) => contentLabel(record)} />
        <TextField source="status" sortable={false} />
        <DateField source="date" showTime />
      </Datagrid>
    </List>
  );
}

export function ContentEdit({ kind }: { kind: "posts" | "pages" }) {
  return (
    <Edit resource={kind} mutationMode="pessimistic" transform={postWriteBody}>
      <SimpleForm toolbar={<ContentToolbar />}>
        <ContentFields />
      </SimpleForm>
    </Edit>
  );
}

export function ContentCreate({ kind }: { kind: "posts" | "pages" }) {
  return (
    <Create resource={kind} transform={postWriteBody} redirect="list">
      <SimpleForm defaultValues={{ status: "draft" }}>
        <ContentFields />
      </SimpleForm>
    </Create>
  );
}

function ContentFields() {
  return (
    <>
      <TextInput source="title" format={rawText} parse={identity} fullWidth />
      <TextInput source="content" format={rawText} parse={identity} multiline fullWidth />
      <TextInput source="excerpt" format={rawText} parse={identity} multiline fullWidth />
      <TextInput source="slug" />
      <SelectInput source="status" choices={EDIT_STATUSES} />
    </>
  );
}

function identity(value: string): string {
  return value;
}

function ContentToolbar() {
  return (
    <Toolbar>
      <SaveButton />
      <RemoveButton />
    </Toolbar>
  );
}

function RemoveButton() {
  const record = useRecordContext<{ status?: string }>();
  if (!record) {
    return null;
  }
  const force = record.status === "trash";
  const label = force ? "Delete permanently" : "Move to Trash";
  return (
    <DeleteButton
      mutationMode="pessimistic"
      label={label}
      confirmTitle={label}
      confirmContent={
        force
          ? "Delete this item permanently? This cannot be undone."
          : "Move this item to the Trash?"
      }
      mutationOptions={{ meta: { force } }}
    />
  );
}

function ContentBulkDelete() {
  const { selectedIds, data } = useListContext<{ id: Identifier; status?: string }>();
  const resource = useResourceContext();
  const dataProvider = useDataProvider();
  const notify = useNotify();
  const refresh = useRefresh();
  const unselectAll = useUnselectAll(resource);
  const [open, setOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const byId = new Map((data ?? []).map((row) => [String(row.id), row]));
  const permanent =
    selectedIds.length > 0 &&
    selectedIds.every((id) => byId.get(String(id))?.status === "trash");
  const label = permanent ? "Delete permanently" : "Move to Trash";

  const confirm = async () => {
    if (!resource) {
      return;
    }
    setPending(true);
    try {
      await Promise.all(
        selectedIds.map((id) => {
          const row = byId.get(String(id));
          return dataProvider.delete(resource, {
            id,
            previousData: row ?? { id },
            meta: { force: row?.status === "trash" },
          });
        }),
      );
      unselectAll();
      refresh();
      setOpen(false);
      notify(permanent ? "Deleted" : "Moved to the Trash", { type: "info" });
    } catch (err) {
      notify(err instanceof Error ? err.message : "Could not delete.", { type: "error" });
      refresh();
    } finally {
      setPending(false);
    }
  };

  if (selectedIds.length === 0) {
    return null;
  }
  return (
    <>
      <Button label={label} onClick={() => setOpen(true)} />
      <Confirm
        isOpen={open}
        loading={pending}
        title={label}
        content={
          permanent
            ? "Delete the selected items permanently? This cannot be undone."
            : "Move the selected items to the Trash? Items already in the Trash are deleted permanently."
        }
        onConfirm={() => {
          void confirm();
        }}
        onClose={() => setOpen(false)}
      />
    </>
  );
}
