import { chunks, insertAtCaret, pickVoice, speechText } from "./speech";

describe("speechText", () => {
  test("replaces fenced code blocks with (code)", () => {
    const md = "Look:\n```ts\nconst a = 1;\n```\nDone.";
    expect(speechText(md)).toBe("Look: (code) Done.");
  });

  test("keeps inline code text, link text and drops images", () => {
    expect(speechText("Run `ls` then see [the docs](https://example.com) and ![cat](cat.png)")).toBe(
      "Run ls then see the docs and",
    );
  });

  test("strips markdown characters, table pipes and list markers", () => {
    const md = [
      "# Title",
      "**bold** and _em_ and ~~gone~~",
      "> quoted",
      "- one",
      "1. two",
      "| a | b |",
      "|---|---|",
      "| 1 | 2 |",
    ].join("\n");
    expect(speechText(md)).toBe("Title bold and em and gone quoted one two a b 1 2");
  });

  test("collapses whitespace", () => {
    expect(speechText("  a   b\n\n c  ")).toBe("a b c");
  });
});

describe("chunks", () => {
  test("packs sentences up to max", () => {
    expect(chunks("One. Two! Three?", 12)).toEqual(["One. Two!", "Three?"]);
  });

  test("splits a long sentence at the last space before max", () => {
    expect(chunks("hello world again", 10)).toEqual(["hello", "world", "again"]);
  });

  test("returns nothing for empty text", () => {
    expect(chunks("   ")).toEqual([]);
  });

  test("keeps ordinary sentences whole by default", () => {
    const a = "First sentence here.";
    const b = "Second sentence here.";
    expect(chunks(`${a} ${b}`)).toEqual([`${a} ${b}`]);
  });
});

describe("insertAtCaret", () => {
  test("inserts at the caret with a space when the character before is not whitespace", () => {
    expect(insertAtCaret("Hi", 2, 2, "there")).toEqual({ value: "Hi there", caret: 8 });
  });

  test("does not add a space at the start or after whitespace", () => {
    expect(insertAtCaret("", 0, 0, "Hi")).toEqual({ value: "Hi", caret: 2 });
    expect(insertAtCaret("Hi ", 3, 3, "there")).toEqual({ value: "Hi there", caret: 8 });
  });

  test("replaces the selection", () => {
    expect(insertAtCaret("Hello old friend", 6, 9, "new")).toEqual({
      value: "Hello new friend",
      caret: 9,
    });
  });
});

describe("pickVoice", () => {
  const voice = (name: string, lang: string, localService = true): SpeechSynthesisVoice =>
    ({ name, lang, localService }) as SpeechSynthesisVoice;

  test("uses the exact name when it is local", () => {
    const chosen = voice("Zira", "en-US");
    expect(pickVoice([voice("David", "en-GB"), chosen], "Zira")).toBe(chosen);
  });

  test("ignores voices that are not local", () => {
    const remote = voice("Zira", "en-US", false);
    const local = voice("Mark", "en-US");
    expect(pickVoice([remote, local], "Zira")).toBe(local);
  });

  test("falls back to the first local English voice, then the first local voice", () => {
    const english = voice("Mark", "en-GB");
    const french = voice("Henri", "fr-FR");
    expect(pickVoice([french, english], "Missing")).toBe(english);
    expect(pickVoice([french], "Missing")).toBe(french);
  });

  test("returns null when no local voice exists", () => {
    expect(pickVoice([voice("Zira", "en-US", false)], "Zira")).toBeNull();
    expect(pickVoice([], "")).toBeNull();
  });
});
