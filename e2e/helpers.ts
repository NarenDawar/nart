// Small helpers shared by the specs. They read the page the way a person
// would (labels and visible text), never the app's internals, except for one
// question to the engine: is it ready yet?
import { existsSync, readdirSync } from "node:fs";
import { browser, $, $$, expect } from "@wdio/globals";

export const SECOND = 1000;
export const MINUTE = 60 * SECOND;

/** Asks the app whether the model has finished loading. */
export async function engineReady(): Promise<boolean> {
  const phase = await browser.execute(() => {
    const w = window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string) => Promise<{ phase: string }> };
    };
    return w.__TAURI_INTERNALS__.invoke("engine_status").then(
      (s) => s.phase,
      () => "error",
    );
  });
  return phase === "ready";
}

export async function waitForEngine(timeout = 3 * MINUTE): Promise<void> {
  await browser.waitUntil(engineReady, {
    timeout,
    interval: 1000,
    timeoutMsg: "The model did not finish loading",
  });
}

/** Waits for the notebook (not first run) to be on screen. */
export async function waitForNotebook(): Promise<void> {
  await $("h1.page-title").waitForDisplayed({ timeout: 60 * SECOND });
}

export async function newPage(): Promise<void> {
  // The sidebar action, not a listed page that is still titled "New page".
  await $("button.sidebar__action=New page").click();
  await expect($("h1.page-title")).toHaveText("New page");
}

export async function openSettings(): Promise<void> {
  await $("button=Settings").click();
  await expect($("h1.page-title")).toHaveText("Settings");
}

/** Types into the composer and presses Enter. */
export async function send(text: string): Promise<void> {
  const box = $('textarea[aria-label="Message"]');
  await box.waitForEnabled();
  await box.click();
  await box.setValue(text);
  await browser.keys("Enter");
}

/** Waits until no reply is being written (the stop button is gone). */
export async function waitForIdle(timeout = 3 * MINUTE): Promise<void> {
  await browser.waitUntil(
    async () => {
      const stop = await $$('button[aria-label="Stop writing"]');
      const streaming = await $$('.msg--assistant[data-status="streaming"]');
      return stop.length === 0 && streaming.length === 0;
    },
    { timeout, interval: 500, timeoutMsg: "A reply was still being written" },
  );
}

/** The text of the last reply on the page. */
export async function lastReplyText(): Promise<string> {
  const replies = await $$(".msg--assistant .reply");
  const last = replies.at(-1);
  return last === undefined ? "" : await last.getText();
}

/**
 * Refuses to go on unless the app is provably using this run's temporary
 * folder: its database (or key file) appears there. If the environment did not
 * reach the app, it is using the real notebook, and a spec must not touch it.
 */
export async function assertIsolated(): Promise<void> {
  const dir = process.env["MOSS_DEV_DATA_DIR"];
  if (dir === undefined || dir === "") throw new Error("MOSS_DEV_DATA_DIR is not set for the run");
  const seen = () => existsSync(`${dir}.devkey`) && existsSync(dir) && readdirSync(dir).length > 0;
  try {
    await browser.waitUntil(async () => Promise.resolve(seen()), {
      timeout: 30 * SECOND,
      interval: 500,
    });
  } catch {
    throw new Error(
      `The app is not using the temporary data folder ${dir}. Stopping before anything is written to the real notebook.`,
    );
  }
}

/** The page's token limit, from the engine's running context. */
export async function pageLimit(): Promise<number> {
  return await browser.execute(() => {
    const w = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (cmd: string, args: object) => Promise<{ limit: number }>;
      };
    };
    return w.__TAURI_INTERNALS__
      .invoke("page_room", { conversationId: null, leafId: null })
      .then((r) => r.limit);
  });
}
