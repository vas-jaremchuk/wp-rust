import type { ComponentType } from "react";
import { AppBar, Layout, Menu, type LayoutProps } from "react-admin";
import {
  CategoriesIcon,
  DashboardIcon,
  PagesIcon,
  PostsIcon,
  ProfileIcon,
  TagsIcon,
  UsersIcon,
} from "./icons";

// Light sidebar in the style of Drupal's Gin admin theme: white panel, dark text,
// grey outline icons, blue text and icon plus a blue edge for the current screen.
const ink = "#1d2327";
const iconGrey = "#50575e";
const accent = "#2271b1";

export function WpLayout(props: LayoutProps) {
  return (
    <Layout
      {...props}
      className="wp-shell"
      menu={WpMenu}
      appBar={WpAppBar}
      sx={{
        "& .MuiAppBar-root": { backgroundColor: ink, color: "#f0f0f1" },
        // react-admin keeps the drawer paper transparent; the fixed panel inside it
        // is what fills the sidebar column, so the background goes there.
        "& .RaSidebar-fixed": {
          backgroundColor: "#fff",
          borderRight: "1px solid #dcdcde",
        },
        "& .RaMenuItemLink-root": {
          color: ink,
          minHeight: 44,
          fontSize: 14,
          "&:hover": { backgroundColor: "#f0f0f1" },
        },
        "& .RaMenuItemLink-icon": { color: iconGrey, minWidth: 40 },
        "& .RaMenuItemLink-active": {
          backgroundColor: "rgba(34, 113, 177, 0.08)",
          color: accent,
          fontWeight: 600,
          boxShadow: `inset 3px 0 0 ${accent}`,
          "& .RaMenuItemLink-icon": { color: accent },
        },
      }}
    />
  );
}

function WpAppBar() {
  return <AppBar sx={{ backgroundColor: ink, color: "#f0f0f1" }} />;
}

const WpMenu: ComponentType = () => (
  <Menu>
    <Menu.DashboardItem leftIcon={<DashboardIcon />} />
    <Menu.Item to="/posts" primaryText="Posts" leftIcon={<PostsIcon />} />
    <Menu.Item to="/pages" primaryText="Pages" leftIcon={<PagesIcon />} />
    <Menu.Item to="/categories" primaryText="Categories" leftIcon={<CategoriesIcon />} />
    <Menu.Item to="/tags" primaryText="Tags" leftIcon={<TagsIcon />} />
    <Menu.Item to="/users" primaryText="Users" leftIcon={<UsersIcon />} />
    <Menu.Item to="/profile" primaryText="Profile" leftIcon={<ProfileIcon />} />
  </Menu>
);
