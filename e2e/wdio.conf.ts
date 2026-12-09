import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { existsSync, rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { startHarness, type Harness } from "./harness.ts";

const here = dirname(fileURLToPath(import.meta.url));
const app =
  process.env["MOSS_E2E_APP"] ??
  resolve(here, "..", "src-tauri", "target", "debug", "localchat.exe");

let harness: Harness | null = null;
let driver: ChildProcess | null = null;

/** msedgedriver: MOSS_E2E_EDGEDRIVER (a file or its folder), else on PATH. */
function edgeDriver(): string {
  const given = process.env["MOSS_E2E_EDGEDRIVER"];
  if (given === undefined || given === "") return "msedgedriver.exe";
  return given.toLowerCase().endsWith(".exe") ? given : join(given, "msedgedriver.exe");
}

export const config: WebdriverIO.Config = {
  runner: "local",
  hostname: "127.0.0.1",
  port: 4444,
  path: "/",
  // Both files run in this order and share one data folder.
  specs: [
    resolve(here, "first-run.e2e.ts"),
    resolve(here, "chat.e2e.ts"),
    resolve(here, "compare.e2e.ts"),
  ],
  // One app at a time.
  maxInstances: 1,
  // Stop at the first failed spec: later specs write into the same folder.
  bail: 1,
  capabilities: [
    {
      maxInstances: 1,
      "tauri:options": { application: app },
    } as WebdriverIO.Capabilities,
  ],
  reporters: ["spec"],
  framework: "mocha",
  mochaOpts: { ui: "bdd", timeout: 20 * 60 * 1000 },
  logLevel: "warn",
  waitforTimeout: 30_000,
  connectionRetryTimeout: 120_000,
  connectionRetryCount: 1,

  // Runs once, before any session: set up the isolated folder, serve the test
  // model, then start tauri-driver. The app inherits this environment.
  onPrepare: async () => {
    if (!existsSync(app)) {
      throw new Error(`The debug app is not built: ${app}. Run pnpm e2e, which builds it first.`);
    }
    harness = await startHarness();
    Object.assign(process.env, harness.env);
    driver = spawn("tauri-driver", ["--native-driver", edgeDriver()], {
      stdio: [null, process.stdout, process.stderr],
      env: process.env,
    });
    driver.on("error", (e) => {
      console.error(`tauri-driver could not start: ${e.message}`);
    });
    // Give it a moment to listen on 4444.
    await new Promise((r) => setTimeout(r, 2000));
  },

  onComplete: async () => {
    // Stop everything tauri-driver started (msedgedriver, the app, the
    // engine). Only the process this run spawned, and its children.
    if (driver?.pid !== undefined) {
      spawnSync("taskkill", ["/T", "/F", "/PID", String(driver.pid)], { stdio: "ignore" });
    }
    harness?.server.close();
    if (harness !== null && process.env["MOSS_E2E_KEEP"] !== "1") {
      await removeFolder(harness.root);
    }
  },
};

/** Deletes a folder, retrying briefly while Windows still holds a file. */
async function removeFolder(path: string): Promise<void> {
  for (let attempt = 1; attempt <= 5; attempt++) {
    try {
      rmSync(path, { recursive: true, force: true });
      return;
    } catch (e) {
      if (attempt === 5) {
        console.warn(`Could not remove ${path}: ${String(e)}`);
        return;
      }
      await new Promise((r) => setTimeout(r, 1000));
    }
  }
}
