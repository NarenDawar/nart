import { $, expect } from "@wdio/globals";
import { MINUTE, SECOND, assertIsolated, waitForNotebook } from "./helpers.ts";

describe("first run", () => {
  before(assertIsolated);

  it("first run: welcome → hardware → download → updates off → new page", async () => {
    // Welcome.
    await expect($("h1")).toHaveText("Welcome to Nart", { wait: 60 * SECOND });
    await $("button=Get started").click();

    // What this PC can run, with the catalog's one model (a local test file).
    await expect($("h1")).toHaveText("What this PC can run", { wait: 30 * SECOND });
    const download = $("button*=Download SmolLM2");
    await download.waitForClickable({ timeout: 30 * SECOND });
    await download.click();

    // The download finishes on its own and moves to the updates question.
    await expect($("h1")).toHaveText("Check for updates automatically?", { wait: 5 * MINUTE });
    // Updates are off unless the person turns them on.
    const updates = $('input[role="switch"]');
    expect(await updates.isSelected()).toBe(false);
    await $("button=Continue").click();

    // The speed check loads the model and times a short reply.
    await expect($("h1")).toHaveText("A quick speed check", { wait: 30 * SECOND });
    const start = $("button=Start writing");
    await start.waitForClickable({ timeout: 5 * MINUTE });
    await start.click();

    // A new page, ready to write on.
    await waitForNotebook();
    await expect($("h1.page-title")).toHaveText("New page");
    await expect($('textarea[aria-label="Message"]')).toBeDisplayed();
  });
});
