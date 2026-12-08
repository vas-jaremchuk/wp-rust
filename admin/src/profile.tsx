import { Card, CardContent, Typography } from "@mui/material";
import { Title, useGetOne } from "react-admin";

type ProfileRecord = {
  id: number;
  name?: string;
  slug?: string;
  username?: string;
  email?: string;
  roles?: string[];
};

export function Profile() {
  const { data: record, isPending, error } = useGetOne("users", { id: "me" });
  const data = record as ProfileRecord | undefined;
  return (
    <Card className="glance profile">
      <Title title="Profile" />
      <CardContent>
        <Typography variant="h6" component="h1">
          Profile
        </Typography>
        {isPending ? <p>Loading…</p> : null}
        {error ? <p className="login-error">{error.message}</p> : null}
        {data ? (
          <dl>
            <dt>Name</dt>
            <dd>{data.name}</dd>
            <dt>Username</dt>
            <dd>{data.username || data.slug}</dd>
            {data.email ? (
              <>
                <dt>Email</dt>
                <dd>{data.email}</dd>
              </>
            ) : null}
            <dt>Roles</dt>
            <dd>{Array.isArray(data.roles) ? data.roles.join(", ") : ""}</dd>
          </dl>
        ) : null}
      </CardContent>
    </Card>
  );
}
