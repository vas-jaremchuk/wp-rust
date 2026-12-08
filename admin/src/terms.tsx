import { Datagrid, List, NumberField, TextField } from "react-admin";

export function CategoryList() {
  return (
    <List
      resource="categories"
      sort={{ field: "name", order: "ASC" }}
      exporter={false}
      perPage={20}
    >
      <TermGrid />
    </List>
  );
}

export function TagList() {
  return (
    <List resource="tags" sort={{ field: "name", order: "ASC" }} exporter={false} perPage={20}>
      <TermGrid />
    </List>
  );
}

function TermGrid() {
  return (
    <Datagrid bulkActionButtons={false}>
      <TextField source="id" />
      <TextField source="name" />
      <TextField source="slug" />
      <NumberField source="count" />
    </Datagrid>
  );
}
