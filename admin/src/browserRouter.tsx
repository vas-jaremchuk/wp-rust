import { createContext, useContext, useState, type ReactNode } from "react";
import {
  createBrowserRouter,
  RouterProvider as DataRouterProvider,
  useInRouterContext,
} from "react-router-dom";
import { reactRouterProvider, type RouterProvider } from "react-admin";

/**
 * Browser history so `/wp-admin/login` and `/wp-admin/setup` are real paths.
 * React-admin's default hash history ignores the path the server falls back
 * to `index.html` for, and with basename `/wp-admin` an empty hash is a 404.
 */
const RouterChildrenContext = createContext<ReactNode>(null);

function RouterChildren() {
  return <>{useContext(RouterChildrenContext)}</>;
}

/** Data router for `/wp-admin/*`. `historyWindow` is set in tests. */
export function createAdminBrowserRouter(basename?: string, historyWindow?: Window) {
  return createBrowserRouter([{ path: "*", element: <RouterChildren /> }], {
    basename,
    window: historyWindow,
  });
}

function BrowserRouterBridge({
  basename,
  children,
}: {
  basename?: string;
  children: ReactNode;
}) {
  const [router] = useState(() => createAdminBrowserRouter(basename));
  return (
    <RouterChildrenContext.Provider value={children}>
      <DataRouterProvider router={router} />
    </RouterChildrenContext.Provider>
  );
}

function AdminRouterWrapper({
  basename,
  children,
}: {
  basename?: string;
  children: ReactNode;
}) {
  const insideRouter = useInRouterContext();
  if (insideRouter) {
    return <>{children}</>;
  }
  return (
    <BrowserRouterBridge key={basename} basename={basename}>
      {children}
    </BrowserRouterBridge>
  );
}

export const browserRouterProvider: RouterProvider = {
  ...reactRouterProvider,
  RouterWrapper: AdminRouterWrapper,
};
