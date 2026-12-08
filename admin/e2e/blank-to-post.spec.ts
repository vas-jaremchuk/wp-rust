import { expect, type APIRequestContext, type Page, test } from "@playwright/test";

const USER = "e2eadmin";
const PASSWORD = "E2e-pass-word-1";
const EMAIL = "e2e@example.com";
const SITE = "E2E Site";
const CATEGORY = "Reports";
const TAG = "Urgent";
const POST_TITLE = "Harbour note";
const POST_REVISED = "Harbour note revised";
const POST_BODY = "Published by the end-to-end test.";
const PARENT_PAGE = "About";
const CHILD_PAGE = "Team";

type Rendered = { rendered?: string };
type PostJson = {
  id: number;
  status?: string;
  title?: Rendered | string;
  content?: Rendered | string;
  categories?: number[];
  tags?: number[];
};
type TermJson = { id: number; name?: string };
type PageJson = { id: number; status?: string; parent?: number; title?: Rendered | string };

function requiredEnv(name: string): string {
  const value = process.env[name];
  if (!value) {
    throw new Error(`${name} is not set. Run scripts/ci-admin.sh.`);
  }
  return value;
}

function rendered(value: Rendered | string | undefined): string {
  if (typeof value === "string") {
    return value;
  }
  return value?.rendered ?? "";
}

test("blank database to published post", async ({ page, request }) => {
  requiredEnv("WP_E2E_SETUP_TOKEN");
  await installSite(page);
  await logIn(page);
  await createCategory(page);
  await createTag(page);
  await publishPost(page);
  await expectPublishedPost(request);
  await reviseAndTrashPost(page);
  await expectTrashedPostHidden(request);
  await publishChildPage(page);
  await expectChildPage(request);
  await logOut(page);
});

async function installSite(page: Page) {
  const token = requiredEnv("WP_E2E_SETUP_TOKEN");
  await page.goto("/wp-admin/");
  await expect(page.getByRole("heading", { name: "Welcome" })).toBeVisible();
  await page.getByLabel("Setup token").fill(token);
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("heading", { name: "Information needed" })).toBeVisible();

  await page.getByLabel("Site title").fill(SITE);
  await expect(page.getByLabel("Site URL")).toHaveValue(/^https?:\/\//);
  await page.getByLabel("Admin username").fill(USER);
  await page.getByLabel("Password").fill(PASSWORD);
  await page.getByLabel("Email").fill(EMAIL);
  const sample = page.getByLabel("Add sample content");
  if (await sample.isChecked()) {
    await sample.uncheck();
  }

  await page.getByRole("button", { name: "Install" }).click();
  await expect(page.getByRole("heading", { name: "Success" })).toBeVisible({ timeout: 60_000 });
  await expect(page.getByText("The site is installed.")).toBeVisible();
}

async function logIn(page: Page) {
  await page.getByRole("link", { name: "Log in" }).click();
  await page.getByLabel("Username or Email Address").fill(USER);
  await page.getByLabel("Password").fill(PASSWORD);
  await page.getByRole("button", { name: "Log In" }).click();
  await expect(page.getByRole("heading", { name: SITE })).toBeVisible();
}

async function createCategory(page: Page) {
  await page.goto("/wp-admin/categories");
  await page.getByLabel("Name").fill(CATEGORY);
  await page.getByRole("button", { name: "Add New Category" }).click();
  await expect(page.locator("tbody").getByText(CATEGORY, { exact: true })).toBeVisible();
}

async function createTag(page: Page) {
  await page.goto("/wp-admin/tags");
  await page.getByLabel("Name").fill(TAG);
  await page.getByRole("button", { name: "Add New Tag" }).click();
  await expect(page.locator("tbody").getByText(TAG, { exact: true })).toBeVisible();
}

function titleField(page: Page) {
  return page.getByRole("textbox", { name: "Title", exact: true });
}

async function publishPost(page: Page) {
  await page.goto("/wp-admin/posts/create");
  await titleField(page).fill(POST_TITLE);
  await page.getByRole("button", { name: "HTML" }).click();
  await page.getByLabel("HTML source").fill(`<p>${POST_BODY}</p>`);
  await page.getByRole("checkbox", { name: CATEGORY, exact: true }).check();
  await page.getByRole("textbox", { name: "Add a tag" }).fill(TAG);
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.getByRole("button", { name: `Remove ${TAG}` })).toBeVisible();
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page).toHaveURL(/\/wp-admin\/posts\/?(?:\?.*)?$/);
  await expect(page.getByRole("link", { name: POST_TITLE, exact: true })).toBeVisible();
}

async function expectPublishedPost(request: APIRequestContext) {
  const posts = await publicList<PostJson>(request, "/wp-json/wp/v2/posts?per_page=100");
  const post = posts.find((item) => rendered(item.title) === POST_TITLE);
  expect(post, "published post is missing from /wp-json/wp/v2/posts").toBeTruthy();
  expect(post?.status).toBe("publish");
  expect(rendered(post?.content)).toContain(POST_BODY);

  const categories = await publicList<TermJson>(request, "/wp-json/wp/v2/categories?per_page=100");
  const tags = await publicList<TermJson>(request, "/wp-json/wp/v2/tags?per_page=100");
  const category = categories.find((term) => term.name === CATEGORY);
  const tag = tags.find((term) => term.name === TAG);
  expect(category, "category is missing from the REST API").toBeTruthy();
  expect(tag, "tag is missing from the REST API").toBeTruthy();
  expect(post?.categories ?? []).toContain(category?.id);
  expect(post?.tags ?? []).toContain(tag?.id);
}

async function reviseAndTrashPost(page: Page) {
  await page.getByRole("link", { name: POST_TITLE, exact: true }).click();
  await expect(titleField(page)).toHaveValue(POST_TITLE);
  await titleField(page).fill(POST_REVISED);
  const updated = page.waitForResponse(
    (response) =>
      response.request().method() === "POST" &&
      /\/wp-json\/wp\/v2\/posts\/\d+/.test(response.url()) &&
      response.ok(),
  );
  await page.getByRole("button", { name: "Update", exact: true }).click();
  await updated;
  await expect(titleField(page)).toHaveValue(POST_REVISED);

  page.once("dialog", async (dialog) => {
    expect(dialog.message()).toContain("Trash");
    await dialog.accept();
  });
  const trashed = page.waitForResponse(
    (response) => response.request().method() === "DELETE" && response.ok(),
  );
  await page.getByRole("button", { name: "Move to Trash" }).click();
  await trashed;
  await expect(page).toHaveURL(/\/wp-admin\/posts\/?(?:\?.*)?$/);
  await page.locator(".post-tabs").getByRole("button", { name: /^Trash/ }).click();
  await expect(page.getByRole("row", { name: POST_REVISED })).toBeVisible();
}

async function expectTrashedPostHidden(request: APIRequestContext) {
  const posts = await publicList<PostJson>(request, "/wp-json/wp/v2/posts?per_page=100");
  const visible = posts.filter((item) => rendered(item.title).includes("Harbour"));
  expect(visible).toEqual([]);
}

async function publishChildPage(page: Page) {
  await page.goto("/wp-admin/pages/create");
  await titleField(page).fill(PARENT_PAGE);
  await expect(page.getByRole("button", { name: "Publish", exact: true })).toBeEnabled();
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page).toHaveURL(/\/wp-admin\/pages\/?(?:\?.*)?$/);
  await expect(page.getByRole("link", { name: PARENT_PAGE, exact: true })).toBeVisible();

  await page.goto("/wp-admin/pages/create");
  await titleField(page).fill(CHILD_PAGE);
  const parent = page.getByLabel("Parent");
  await expect(parent.locator("option", { hasText: PARENT_PAGE })).toHaveCount(1);
  await parent.selectOption({ label: PARENT_PAGE });
  await expect(page.getByRole("button", { name: "Publish", exact: true })).toBeEnabled();
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page).toHaveURL(/\/wp-admin\/pages\/?(?:\?.*)?$/);
  await expect(page.getByRole("link", { name: CHILD_PAGE, exact: true })).toBeVisible();
}

async function expectChildPage(request: APIRequestContext) {
  const pages = await publicList<PageJson>(request, "/wp-json/wp/v2/pages?per_page=100");
  const parent = pages.find((item) => rendered(item.title) === PARENT_PAGE);
  const child = pages.find((item) => rendered(item.title) === CHILD_PAGE);
  expect(parent, "parent page is missing from the REST API").toBeTruthy();
  expect(child, "child page is missing from the REST API").toBeTruthy();
  expect(parent?.status).toBe("publish");
  expect(child?.status).toBe("publish");
  expect(child?.parent).toBe(parent?.id);
}

async function logOut(page: Page) {
  await page.getByRole("button", { name: "Profile" }).click();
  await page.getByRole("menuitem", { name: "Logout" }).click();
  await expect(page.getByRole("button", { name: "Log In" })).toBeVisible();
  const stored = await page.evaluate(() => sessionStorage.getItem("wp-rust.admin"));
  expect(stored).toBeNull();
  await page.goto("/wp-admin/posts");
  await expect(page).toHaveURL(/\/wp-admin\/login\/?(?:\?.*)?$/);
  await expect(page.getByLabel("Username or Email Address")).toBeVisible();
}

async function publicList<T>(request: APIRequestContext, path: string): Promise<T[]> {
  const response = await request.get(path);
  expect(response.ok(), `${path} returned ${response.status()}`).toBeTruthy();
  const body: unknown = await response.json();
  expect(Array.isArray(body), `${path} did not return a list`).toBeTruthy();
  return body as T[];
}
