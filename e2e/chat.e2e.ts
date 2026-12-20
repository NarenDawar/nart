// These run in order in one file because they build on each other: the chat
// leaves a page behind for the restart check, and the memory check changes
// the context size, which the app only applies when it starts again.
import { readFileSync } from "node:fs";
import { $, $$, browser, expect } from "@wdio/globals";
import {
  MINUTE,
  SECOND,
  assertIsolated,
  lastReplyText,
  pageLimit,
  newPage,
  openSettings,
  send,
  waitForEngine,
  waitForIdle,
  waitForNotebook,
} from "./helpers.ts";

/** Waits until a reply is streaming and some of its text is on screen. */
async function waitForStreamingText(): Promise<void> {
  await browser.waitUntil(
    async () => {
      const streaming = await $$('.msg--assistant[data-status="streaming"]');
      return streaming.length > 0 && (await lastReplyText()).length > 0;
    },
    { timeout: 2 * MINUTE, interval: 200, timeoutMsg: "No reply text appeared while streaming" },
  );
}

async function stop(): Promise<void> {
  await $('button[aria-label="Stop writing"]').click();
  await waitForIdle();
}

describe("chat", () => {
  before(async () => {
    await assertIsolated();
    await waitForNotebook();
    await waitForEngine();
  });

  it("chat: send, see streamed reply, stop, regenerate, switch branch", async () => {
    await newPage();
    await send("Write a long story about a lighthouse keeper. Make it at least 500 words.");

    // The reply streams in, and stopping it keeps what was written.
    await waitForStreamingText();
    await stop();
    await expect($(".msg__status")).toHaveText("Stopped");
    const first = await lastReplyText();
    expect(first.length).toBeGreaterThan(0);
    // One version so far: no version switcher yet.
    expect(await $$(".branches__count")).toHaveLength(0);

    // Writing again makes a second version, which is also stopped early.
    const again = await $$('button[aria-label="Write again"]');
    await again[again.length - 1]?.click();
    await waitForStreamingText();
    await stop();
    await expect($(".branches__count")).toHaveText("2 of 2");
    const second = await lastReplyText();

    // Switching back shows the first version, and forward the second.
    await $('button[aria-label="Previous version"]').click();
    await expect($(".branches__count")).toHaveText("1 of 2");
    expect(await lastReplyText()).toBe(first);
    await $('button[aria-label="Next version"]').click();
    await expect($(".branches__count")).toHaveText("2 of 2");
    expect(await lastReplyText()).toBe(second);
    // Leave the page on its first version, to check it after a restart.
    await $('button[aria-label="Previous version"]').click();
    await expect($(".branches__count")).toHaveText("1 of 2");
  });

  it("memory: with context forced to 2048, a long chat shows the condensed mark", async () => {
    // Advanced setting: a 2048 token context, applied when the app starts.
    await openSettings();
    await $("span=Show advanced settings").click();
    const size = $('input.advanced-field__input[placeholder="Automatic"]');
    await size.waitForDisplayed();
    await size.setValue("2048");
    await $("button=Save size").click();
    await expect($("p=Saved.")).toBeDisplayed();

    // Start the app again so the engine loads with that size.
    await browser.reloadSession();
    await waitForNotebook();
    await waitForEngine();
    await newPage();

    // The engine really runs at 2048: the room for one page is under that.
    const limit = await pageLimit();
    expect(limit).toBeGreaterThan(0);
    expect(limit).toBeLessThan(2048);

    const paragraph =
      "The harbour town woke slowly. Fishing boats knocked against the pier, gulls argued over scraps, " +
      "and the baker unlocked her shop and set out the first loaves of the day. Down the road a ferry " +
      "horn sounded twice, and the schoolchildren hurried past with their bags banging against their " +
      "knees while the old men on the bench compared the weather to every other morning they remembered. ";
    // About 5 turns fill a 2048 context; a 4096 one would need about twice that.
    const turns = 9;
    let condensed = false;
    for (let i = 1; i <= turns && !condensed; i++) {
      await send(`Note ${String(i)}. ${paragraph.repeat(2)} Reply with one short sentence.`);
      await waitForIdle();
      condensed = (await $$(".condensed__toggle")).length > 0;
    }
    expect(condensed).toBe(true);

    // The mark names what happened, and opening it shows the note.
    const mark = $(".condensed__toggle");
    await expect(mark).toHaveText("Earlier messages condensed to make room");
    await mark.click();
    await expect($(".condensed__summary")).toBeDisplayed();
    expect((await $(".condensed__summary").getText()).trim().length).toBeGreaterThan(0);
    await expect($(".composer__meta")).toHaveText(expect.stringContaining("memory used"));
  });

  it("privacy: network log shows exactly the one model download", async () => {
    await openSettings();
    const rowSelector = 'table[aria-label="Requests this app has made"] tbody tr';
    await browser.waitUntil(async () => (await $$(rowSelector)).length > 0, {
      timeout: 15 * SECOND,
      timeoutMsg: "The network log is empty",
    });
    const rows = await $$(rowSelector);
    expect(rows).toHaveLength(1);
    const row = await rows[0]?.getText();
    expect(row).toContain("127.0.0.1");
    expect(row).toContain("Downloading a model");

    // The local server saw exactly one request, for the model.
    const served = readFileSync(process.env["MOSS_E2E_REQUEST_LOG"] ?? "", "utf8")
      .split("\n")
      .filter((l) => l.trim() !== "");
    expect(served).toHaveLength(1);
    expect(served[0]).toMatch(/^GET \/SmolLM2-135M-Instruct-Q8_0\.gguf /);

    // Automatic update checks stayed off.
    const updates = $("label*=Check for updates automatically").$("input");
    expect(await updates.isSelected()).toBe(false);
  });

  it("restart keeps the conversation and it is searchable", async () => {
    await browser.reloadSession();
    await waitForNotebook();

    // Both pages from this run are still in the list.
    await browser.waitUntil(async () => (await $$(".page-item__open")).length >= 2, {
      timeout: 30 * SECOND,
      timeoutMsg: "The earlier pages were not listed after a restart",
    });

    // Search finds the first page by a word from the conversation.
    await $('input[aria-label="Search pages"]').setValue("lighthouse");
    await browser.waitUntil(async () => (await $$(".page-item__open")).length === 1, {
      timeout: 15 * SECOND,
      timeoutMsg: "Search did not narrow the list to the one page",
    });
    await $(".page-item__open").click();

    // The conversation is back, on the version it was left on.
    await expect($(".bubble")).toHaveText(expect.stringContaining("lighthouse keeper"));
    await expect($(".branches__count")).toHaveText("1 of 2");
    expect((await lastReplyText()).length).toBeGreaterThan(0);
  });
});
