import { useEffect, useState } from "react";
import { Admin, CustomRoutes, Resource } from "react-admin";
import { Route } from "react-router-dom";
import { createAuthProvider } from "./authProvider";
import { browserRouterProvider } from "./browserRouter";
import { apiBase } from "./config";
import { ContentCreate, ContentEdit, ContentList } from "./content";
import { contentLabel } from "./writeBody";
import { createDataProvider } from "./dataProvider";
import { Dashboard } from "./dashboard";
import { WpLayout } from "./layout";
import { LoginPage } from "./login";
import { Profile } from "./profile";
import { fetchSetupStatus, nextAdminLocation } from "./setup";
import { InstalledSetupRedirect, SetupWizard } from "./setupScreen";
import { CategoryList, TagList } from "./terms";
import { UserList } from "./users";

const dataProvider = createDataProvider(apiBase);
const authProvider = createAuthProvider(apiBase);

type GateState =
  | { phase: "loading" }
  | { phase: "error"; message: string }
  | { phase: "setup"; needsToken: boolean }
  | { phase: "admin" };

export function App() {
  const gate = useSetupGate();
  if (gate.phase === "loading") {
    return (
      <main className="wp-login">
        <p>Checking whether this site is installed…</p>
      </main>
    );
  }
  if (gate.phase === "error") {
    return (
      <main className="wp-login">
        <p className="login-error">{gate.message}</p>
        <p className="login-note">Reload the page to try again.</p>
      </main>
    );
  }
  if (gate.phase === "setup") {
    return <SetupWizard apiBase={apiBase} needsToken={gate.needsToken} />;
  }
  return <AdminApp />;
}

function useSetupGate(): GateState {
  const [state, setState] = useState<GateState>({ phase: "loading" });
  useEffect(() => {
    let cancelled = false;
    fetchSetupStatus(apiBase).then(
      (status) => {
        if (cancelled) {
          return;
        }
        const next = nextAdminLocation(status.installed, window.location.pathname);
        if (next) {
          window.history.replaceState(null, "", next);
        }
        setState(
          status.installed ? { phase: "admin" } : { phase: "setup", needsToken: status.needsToken },
        );
      },
      (error: unknown) => {
        if (cancelled) {
          return;
        }
        const message = error instanceof Error ? error.message : "Could not check setup.";
        setState({ phase: "error", message });
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);
  return state;
}

function AdminApp() {
  return (
    <Admin
      basename="/wp-admin"
      routerProvider={browserRouterProvider}
      title="wp-rust"
      dataProvider={dataProvider}
      authProvider={authProvider}
      layout={WpLayout}
      loginPage={LoginPage}
      dashboard={Dashboard}
      requireAuth
    >
      <CustomRoutes noLayout>
        <Route path="/setup" element={<InstalledSetupRedirect />} />
      </CustomRoutes>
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
