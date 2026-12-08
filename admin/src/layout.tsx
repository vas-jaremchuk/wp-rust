import type { ComponentType } from "react";
import { AppBar, Layout, Menu, type LayoutProps } from "react-admin";

export function WpLayout(props: LayoutProps) {
  return (
    <Layout
      {...props}
      className="wp-shell"
      menu={WpMenu}
      appBar={WpAppBar}
      sx={{
        "& .MuiAppBar-root": { backgroundColor: "#1d2327", color: "#f0f0f1" },
        "& .MuiDrawer-paper": { backgroundColor: "#1d2327", color: "#f0f0f1", borderRight: 0 },
        "& .RaMenuItemLink-root": { color: "#f0f0f1" },
        "& .RaMenuItemLink-active": {
          backgroundColor: "#2271b1",
          color: "#fff",
          boxShadow: "inset 4px 0 0 #72aee6",
        },
      }}
    />
  );
}

function WpAppBar() {
  return <AppBar sx={{ backgroundColor: "#1d2327", color: "#f0f0f1" }} />;
}

const WpMenu: ComponentType = () => (
  <Menu>
    <Menu.DashboardItem />
    <Menu.ResourceItem name="posts" />
    <Menu.ResourceItem name="pages" />
    <Menu.ResourceItem name="categories" />
    <Menu.ResourceItem name="tags" />
    <Menu.ResourceItem name="users" />
    <Menu.Item to="/profile" primaryText="Profile" />
  </Menu>
);
