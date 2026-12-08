import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { ProfileView } from "./profile";
import {
  applicationPasswordsUrl,
  lastUsedLabel,
  parseApplicationPasswords,
} from "./profileModel";
import { TermScreenView } from "./terms";
import {
  canManageTerms,
  displayTerms,
  emptyTermForm,
  parentChoices,
  parentCreatesCycle,
  termWriteBody,
  type TermNode,
} from "./termModel";
import { UserTable } from "./users";
import { postCountParams, userTableRow, usersListParams } from "./userModel";

const news: TermNode = {
  id: 2,
  name: "News",
  slug: "news",
  description: "News posts.",
  count: 4,
  parent: 0,
};
const desk: TermNode = {
  id: 9,
  name: "Desk",
  slug: "desk",
  description: "",
  count: 0,
  parent: 2,
};

describe("term screen", () => {
  it("nests categories and builds the add and edit payloads", () => {
    expect(displayTerms([desk, news]).map((row) => [row.name, row.depth])).toEqual([
      ["News", 0],
      ["Desk", 1],
    ]);
    expect(parentChoices([news, desk], 2).map((choice) => choice.id)).toEqual([]);
    expect(parentChoices([news, desk], 9).map((choice) => choice.label)).toEqual(["News"]);
    expect(parentCreatesCycle([news, desk], 2, 9)).toBe(true);
    expect(parentCreatesCycle([news, desk], 9, 0)).toBe(false);

    const created = termWriteBody(
      { ...emptyTermForm(), name: "  Field  ", description: "Notes", parent: 2 },
      true,
    );
    expect(created).toEqual({ name: "Field", description: "Notes", parent: 2 });
    expect(termWriteBody(emptyTermForm(), false)).toBe("A name is required for this term.");
    expect(canManageTerms({ manage_categories: true })).toBe(true);
    expect(canManageTerms({ edit_posts: true })).toBe(false);
  });

  it("renders the add form and the name, description, slug, and count columns", () => {
    const html = renderToStaticMarkup(
      <TermScreenView
        kind="categories"
        rows={[
          { ...news, depth: 0 },
          { ...desk, depth: 1 },
        ]}
        choices={[{ id: 2, label: "News" }]}
        form={{ ...emptyTermForm(), name: "Field" }}
        editingId={null}
        canManage
        error={null}
        pending={false}
        ready
        onForm={() => {}}
        onSubmit={() => {}}
        onEdit={() => {}}
        onDelete={() => {}}
        onCancel={() => {}}
      />,
    );
    expect(html).toContain("Add New Category");
    expect(html).toContain("Parent Category");
    expect(html).toContain("Description");
    expect(html).toContain("News posts.");
    expect(html).toContain("desk");
    expect(html).toContain(">4<");
    expect(html).toContain("Edit");
    expect(html).toContain("Delete");
  });

  it("hides the form and row actions without manage_categories", () => {
    const html = renderToStaticMarkup(
      <TermScreenView
        kind="tags"
        rows={[
          {
            id: 5,
            name: "Rust",
            slug: "rust",
            description: "Language",
            count: 3,
            parent: 0,
            depth: 0,
          },
        ]}
        choices={[]}
        form={emptyTermForm()}
        editingId={5}
        canManage={false}
        error="The term cannot be deleted."
        pending={false}
        ready
        onForm={() => {}}
        onSubmit={() => {}}
        onEdit={() => {}}
        onDelete={() => {}}
        onCancel={() => {}}
      />,
    );
    expect(html).not.toContain("Add New Tag");
    expect(html).not.toContain("Parent Category");
    expect(html).not.toContain(">Edit<");
    expect(html).toContain("The term cannot be deleted.");
    expect(html).toContain("Rust");
  });
});

describe("users screen", () => {
  it("requests context=edit only when list_users is allowed", () => {
    expect(usersListParams({ list_users: true }).filter).toEqual({ context: "edit" });
    expect(usersListParams({ list_users: true }, 2).pagination).toEqual({ page: 2, perPage: 100 });
    expect(usersListParams({ edit_posts: true }).filter).toEqual({});
    expect(postCountParams(3).filter).toEqual({
      author: 3,
      status: "publish",
      context: "view",
    });
    expect(
      userTableRow(
        {
          id: 3,
          name: "Fixture Editor",
          username: "editor",
          email: "editor@wp.test",
          roles: ["editor"],
        },
        6,
      ),
    ).toMatchObject({
      username: "editor",
      email: "editor@wp.test",
      role: "Editor",
      posts: 6,
    });
    expect(userTableRow({ id: 2, name: "Author", slug: "author" }, 1)?.username).toBe("author");
  });

  it("renders name, username, email, role, and posts", () => {
    const html = renderToStaticMarkup(
      <UserTable
        ready
        error={null}
        editContext
        rows={[
          {
            id: 1,
            name: "Admin",
            username: "admin",
            email: "admin@wp.test",
            role: "Administrator",
            posts: 12,
          },
        ]}
      />,
    );
    expect(html).toContain("Username");
    expect(html).toContain("Email");
    expect(html).toContain("Role");
    expect(html).toContain("Posts");
    expect(html).toContain("admin@wp.test");
    expect(html).toContain("Administrator");
    expect(html).toContain(">12<");
  });
});

describe("profile screen", () => {
  it("parses application passwords and renders revoke", () => {
    expect(applicationPasswordsUrl("http://wp.test")).toBe(
      "http://wp.test/wp-json/wp/v2/users/me/application-passwords",
    );
    expect(applicationPasswordsUrl("http://wp.test/", "abc")).toBe(
      "http://wp.test/wp-json/wp/v2/users/me/application-passwords/abc",
    );
    expect(
      parseApplicationPasswords([
        {
          uuid: "u1",
          name: "wp-rust admin 2026-12-08",
          created: "2026-12-08T00:00:00",
          last_used: null,
          password: "secret",
        },
      ]),
    ).toEqual([
      {
        uuid: "u1",
        name: "wp-rust admin 2026-12-08",
        created: "2026-12-08T00:00:00",
        lastUsed: null,
      },
    ]);
    expect(lastUsedLabel(null)).toBe("Never");

    const html = renderToStaticMarkup(
      <ProfileView
        profile={{
          id: 1,
          name: "Admin",
          username: "admin",
          email: "admin@wp.test",
          roles: ["administrator"],
        }}
        loading={false}
        error={null}
        passwords={[
          {
            uuid: "u1",
            name: "wp-rust admin 2026-12-08",
            created: "2026-12-08T00:00:00",
            lastUsed: null,
          },
        ]}
        passwordError={null}
        pendingUuid={null}
        onRevoke={() => {}}
      />,
    );
    expect(html).toContain("admin@wp.test");
    expect(html).toContain("administrator");
    expect(html).toContain("wp-rust admin 2026-12-08");
    expect(html).toContain("Never");
    expect(html).toContain("Revoke");
    expect(html).not.toContain("secret");
  });
});
