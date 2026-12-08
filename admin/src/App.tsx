import { Admin, CustomRoutes, Resource } from "react-admin";
import { Route } from "react-router-dom";
import { createAuthProvider } from "./authProvider";
import { apiBase } from "./config";
import { ContentCreate, ContentEdit, ContentList } from "./content";
import { contentLabel } from "./writeBody";
import { createDataProvider } from "./dataProvider";
import { Dashboard } from "./dashboard";
import { WpLayout } from "./layout";
import { LoginPage } from "./login";
import { Profile } from "./profile";
import { CategoryList, TagList } from "./terms";
import { UserList } from "./users";

const dataProvider = createDataProvider(apiBase);
const authProvider = createAuthProvider(apiBase);

export function App() {
  return (
    <Admin
      basename="/wp-admin"
      title="wp-rust"
      dataProvider={dataProvider}
      authProvider={authProvider}
      layout={WpLayout}
      loginPage={LoginPage}
      dashboard={Dashboard}
      requireAuth
    >
      <CustomRoutes>
        <Route path="/profile" element={<Profile />} />
      </CustomRoutes>
      <Resource
        name="posts"
        options={{ label: "Posts" }}
        list={PostList}
        edit={PostEdit}
        create={PostCreate}
        recordRepresentation={contentLabel}
      />
      <Resource
        name="pages"
        options={{ label: "Pages" }}
        list={PageList}
        edit={PageEdit}
        create={PageCreate}
        recordRepresentation={contentLabel}
      />
      <Resource name="categories" options={{ label: "Categories" }} list={CategoryList} />
      <Resource name="tags" options={{ label: "Tags" }} list={TagList} />
      <Resource name="users" options={{ label: "Users" }} list={UserList} />
    </Admin>
  );
}

function PostList() {
  return <ContentList kind="posts" />;
}

function PostEdit() {
  return <ContentEdit kind="posts" />;
}

function PostCreate() {
  return <ContentCreate kind="posts" />;
}

function PageList() {
  return <ContentList kind="pages" />;
}

function PageEdit() {
  return <ContentEdit kind="pages" />;
}

function PageCreate() {
  return <ContentCreate kind="pages" />;
}
