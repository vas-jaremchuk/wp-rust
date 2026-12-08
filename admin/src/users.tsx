import { Datagrid, FunctionField, List, TextField } from "react-admin";

export function UserList() {
  return (
    <List
      resource="users"
      filter={{ context: "edit" }}
      sort={{ field: "name", order: "ASC" }}
      exporter={false}
    >
      <Datagrid bulkActionButtons={false}>
        <TextField source="id" />
        <TextField source="name" />
        <TextField source="slug" />
        <FunctionField
          label="Roles"
          render={(record) => (Array.isArray(record?.roles) ? record.roles.join(", ") : "")}
        />
      </Datagrid>
    </List>
  );
}
