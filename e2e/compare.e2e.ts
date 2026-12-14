// This runs after first-run and chat in the same data folder. It installs a
// second copy of the test model, so there are two models to compare, then
// checks the blind compare path from voting through to keeping the chat.
import { $, $$, browser, expect } from "@wdio/globals";
import {
  MINUTE,
  SECOND,
  assertIsolated,
  lastReplyText,
  waitForEngine,
  waitForNotebook,
} from "./helpers.ts";
import { SECOND_MODEL_ID, SECOND_MODEL_NAME } from "./harness.ts";

/** Asks the app's backend a question, the way the app itself does. */
async function invoke<T>(cmd: string, args: object = {}): Promise<T> {
  return (await browser.execute(
    (c: string, a: object) => {
      const w = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: object) => Promise<unknown>;
        };
      };
      return w.__TAURI_INTERNALS__.invoke(c, a);
    },
    cmd,
    args,
  )) as T;
}

async function openCompare(): Promise<void> {
  await $(".sidebar__foot").$("button=Compare").click();
  await expect($("h1.page-title")).toHaveText("Compare");
}

describe("compare", () => {
  before(async () => {
    await assertIsolated();
    await waitForNotebook();
    await waitForEngine();
    await invoke("download_library_model", { modelId: SECOND_MODEL_ID });
    await browser.waitUntil(
      async () => (await invoke<{ installed: unknown[] }>("library_view")).installed.length >= 2,
      {
        timeout: 5 * MINUTE,
        interval: 1000,
        timeoutMsg: "The second model did not finish installing",
      },
    );
  });

  it("compare: two answers, vote, names show, keep chatting, listed", async () => {
    const prompt = "Say hello in one short sentence.";
    await openCompare();

    // Both pickers chose a different model.
    const first = await $("#compare-first").getValue();
    const second = await $("#compare-second").getValue();
    expect(first).not.toBe("");
    expect(second).not.toBe("");
    expect(first).not.toBe(second);

    // Start the comparison and wait for both answers to finish.
    await $("#compare-prompt").setValue(prompt);
    await $('form.compare-start button[type="submit"]').click();
    await browser.waitUntil(
      async () => (await $$('section.answer[data-state="done"]')).length === 2,
      { timeout: 5 * MINUTE, interval: 500, timeoutMsg: "Both answers did not finish" },
    );

    // Before voting, the model names are hidden.
    expect(await $$(".answer__name")).toHaveLength(0);
    const before = await $(".compare-session").getText();
    expect(before).not.toContain("SmolLM2");
    expect(before).not.toContain(SECOND_MODEL_NAME);

    // Remember answer A, then vote for it with the keyboard.
    const answers = await $$("section.answer .answer__body");
    const answerA = (await answers[0]?.getText()) ?? "";
    expect(answerA.length).toBeGreaterThan(0);
    await $(".compare-question__label").click();
    await browser.keys("a");

    // After the vote, both model names are shown. Wait for their text too: a
    // name can be in the page a moment before it reads as visible text.
    const shownNames = async (): Promise<string[]> => {
      const texts: string[] = [];
      for (const n of await $$(".answer__name")) texts.push((await n.getText()).trim());
      return texts;
    };
    await browser.waitUntil(
      async () => {
        const names = await shownNames();
        return names.length === 2 && names.every((n) => n !== "");
      },
      { timeout: 30 * SECOND, timeoutMsg: "The model names did not appear after the vote" },
    );
    const namesText = (await shownNames()).join(" ");
    expect(namesText).toContain(SECOND_MODEL_NAME);
    expect(namesText).toContain("SmolLM2");

    // Keep chatting with the winner (A, the first such button).
    const keep = await $$("button*=Keep chatting with");
    await keep[0]?.click();
    await browser.waitUntil(async () => (await $("h1.page-title").getText()) !== "Compare", {
      timeout: 30 * SECOND,
      timeoutMsg: "Keep chatting did not open a page",
    });
    await expect($(".msg--user")).toHaveText(expect.stringContaining(prompt));
    expect((await lastReplyText()).trim()).toBe(answerA.trim());

    // The comparison is listed under the earlier ones.
    await openCompare();
    const list = $('ul[aria-label="Earlier comparisons"]');
    await expect(list).toBeDisplayed();
    const text = await list.getText();
    expect(text).toContain(prompt);
    expect(text).toContain("A was better");
  });
});
