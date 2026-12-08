import { describe, expect, it } from "vitest";
import { contentLabel, postWriteBody } from "./writeBody";

describe("postWriteBody", () => {
  it("sends raw title and content, including an emptied excerpt and slug", () => {
    expect(
      postWriteBody({
        id: 4,
        title: { raw: "Hello", rendered: "Hello" },
        content: { raw: "<p>Hi</p>", rendered: "<p>Hi</p>" },
        excerpt: { raw: "", rendered: "" },
        status: "publish",
        slug: "",
        _links: {},
      }),
    ).toEqual({
      title: "Hello",
      content: "<p>Hi</p>",
      excerpt: "",
      status: "publish",
      slug: "",
    });
  });

  it("leaves excerpt and slug unchanged when the form did not include them", () => {
    expect(
      postWriteBody({
        title: "Hello",
        content: "Hi",
        status: "draft",
      }),
    ).toEqual({
      title: "Hello",
      content: "Hi",
      status: "draft",
    });
  });
});

describe("contentLabel", () => {
  it("uses the raw title and does not render the title object", () => {
    expect(contentLabel({ title: { raw: "Hello", rendered: "<b>Hello</b>" } })).toBe("Hello");
    expect(contentLabel({ title: { raw: "", rendered: "Hello" } })).toBe("(no title)");
    expect(contentLabel(undefined)).toBe("(no title)");
  });
});
