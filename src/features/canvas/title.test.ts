import { codeTitle, replyTitle } from "./title";

describe("codeTitle", () => {
  test("names the language when there is one", () => {
    expect(codeTitle("python")).toBe("python code");
  });

  test("falls back to Code when there is no language", () => {
    expect(codeTitle(null)).toBe("Code");
    expect(codeTitle("")).toBe("Code");
    expect(codeTitle("   ")).toBe("Code");
  });
});

describe("replyTitle", () => {
  test("takes the first line without markdown marks", () => {
    expect(replyTitle("# Hello **world**")).toBe("Hello world");
  });

  test("falls back to Reply when there is no text", () => {
    expect(replyTitle("")).toBe("Reply");
  });

  test("skips blank lines and drops a leading list marker", () => {
    expect(replyTitle("\n\n- item one")).toBe("item one");
  });

  test("cuts a long line to 60 characters", () => {
    const long = "a".repeat(100);
    expect(replyTitle(long)).toBe("a".repeat(60));
  });
});
