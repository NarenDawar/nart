import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { HardwareView, SetupDownload } from "../../ipc/bindings";

// A fake event bus in place of Tauri's `setup://download`.
const bus = vi.hoisted(() => ({
  download: null as null | ((e: { payload: unknown }) => void),
  net: null as null | ((e: { payload: unknown }) => void),
}));

vi.mock("../../ipc/bindings", () => ({
  commands: {
    fasterEngineStatus: vi.fn(() =>
      Promise.resolve({
        available: false,
        installed: false,
        downloading: false,
        sizeBytes: 0,
        failed: false,
        running: false,
      }),
    ),
    appStatus: vi.fn(),
    hardwareReport: vi.fn(),
    libraryView: vi.fn(),
    listPresets: vi.fn(),
    remoteStatus: vi.fn(),
    startModelDownload: vi.fn(),
    cancelModelDownload: vi.fn(),
    getUpdateChecks: vi.fn(),
    setUpdateChecks: vi.fn(),
    runCalibration: vi.fn(),
    cancelCalibration: vi.fn(),
    engineStatus: vi.fn(),
    retryEngine: vi.fn(),
    resetAfterKeyLoss: vi.fn(),
    discardPartialDownload: vi.fn(),
    listConversations: vi.fn(),
    getThread: vi.fn(),
    pageRoom: vi.fn(),
    webAvailable: vi.fn(),
    getSettings: vi.fn(),
    availableUpdate: vi.fn(),
  },
  events: {
    engineDownload: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    netActivity: {
      listen: vi.fn((cb: (e: { payload: unknown }) => void) => {
        bus.net = cb;
        return Promise.resolve(() => undefined);
      }),
    },
    setupDownload: {
      listen: vi.fn((cb: (e: { payload: unknown }) => void) => {
        bus.download = cb;
        return Promise.resolve(() => undefined);
      }),
    },
    chatStream: {
      listen: vi.fn(() => Promise.resolve(() => undefined)),
    },
    updateProgress: {
      listen: vi.fn(() => Promise.resolve(() => undefined)),
    },
    summonShown: {
      listen: vi.fn(() => Promise.resolve(() => undefined)),
    },
  },
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

import App from "../../App";
import { commands } from "../../ipc/bindings";
import { FirstRun } from "./FirstRun";

const GB = 1024 ** 3;

const VIEW: HardwareView = {
  summary:
    "Your PC has an NVIDIA GeForce RTX 3050 Laptop GPU with 4 GB of graphics memory, which is good for small and medium models.",
  recommendation: {
    modelId: "qwen3.5-4b-q4km",
    reason:
      "Qwen3.5 4B fits this PC's memory and free space and gives the best answers it can run well.",
  },
  recommended: {
    id: "qwen3.5-4b-q4km",
    name: "Qwen3.5 4B",
    blurb: "A well-rounded everyday model.",
    sizeBytes: 2740937888,
    license: "Apache-2.0",
    paramsB: 4,
    seesPictures: false,
    addonBytes: null,
  },
  alternatives: [
    {
      id: "qwen3.5-2b-q4km",
      name: "Qwen3.5 2B",
      blurb: "A smaller, faster model.",
      sizeBytes: 1280835840,
      license: "Apache-2.0",
      paramsB: 2,
      seesPictures: false,
      addonBytes: null,
    },
  ],
  freeDiskBytes: 200 * GB,
};

function emitDownload(p: Partial<SetupDownload>) {
  const payload: SetupDownload = {
    modelId: "qwen3.5-4b-q4km",
    downloaded: 0,
    total: 2740937888,
    bytesPerSec: 0,
    state: "running",
    message: null,
    ...p,
  };
  act(() => {
    bus.download?.({ payload });
  });
}

beforeEach(() => {
  bus.download = null;
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.hardwareReport).mockResolvedValue(VIEW);
  vi.mocked(commands.libraryView).mockResolvedValue({ catalog: [], installed: [], modelDir: "" });
  vi.mocked(commands.listPresets).mockResolvedValue([]);
  vi.mocked(commands.remoteStatus).mockResolvedValue(null);
  vi.mocked(commands.startModelDownload).mockResolvedValue(null);
  vi.mocked(commands.cancelModelDownload).mockResolvedValue(undefined);
  vi.mocked(commands.setUpdateChecks).mockResolvedValue(null);
  vi.mocked(commands.cancelCalibration).mockResolvedValue(undefined);
  vi.mocked(commands.runCalibration).mockReturnValue(new Promise(() => undefined));
  vi.mocked(commands.retryEngine).mockResolvedValue(undefined);
  vi.mocked(commands.engineStatus).mockResolvedValue({
    phase: "ready",
    message: null,
    cpuOnly: false,
    blocked: false,
  });
  vi.mocked(commands.listConversations).mockResolvedValue([]);
  vi.mocked(commands.discardPartialDownload).mockResolvedValue(null);
  vi.mocked(commands.pageRoom).mockResolvedValue({ room: 3000, limit: 3000 });
  vi.mocked(commands.webAvailable).mockResolvedValue({
    available: false,
    provider: "DuckDuckGo",
  });
  vi.mocked(commands.getSettings).mockResolvedValue({
    theme: "system",
    textSize: "medium",
    readingWidth: "medium",
    updateChecks: false,
    showAdvanced: false,
    toolsEnabled: true,
    contextOverride: null,
    searxngUrl: null,
    voiceInputDevice: "",
    voiceReadVoice: "",
    voiceReadRate: 1.0,
  });
  vi.mocked(commands.availableUpdate).mockResolvedValue(null);
});

test("welcome says everything stays on this computer", async () => {
  const user = userEvent.setup();
  render(<FirstRun onDone={() => undefined} />);
  expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent(/Welcome/);
  expect(screen.getByText(/stays on this computer/i)).toBeInTheDocument();
  expect(screen.getByText("On this computer only")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Get started" }));
  expect(await screen.findByRole("heading", { name: "What this PC can run" })).toBeInTheDocument();
});

test("hardware step shows the summary sentence and the recommended model", async () => {
  const user = userEvent.setup();
  render(<FirstRun onDone={() => undefined} initialStep="hardware" />);
  expect(await screen.findByText(VIEW.summary)).toBeInTheDocument();
  const card = screen.getByRole("region", { name: "Qwen3.5 4B" });
  expect(within(card).getByText("2.6 GB download")).toBeInTheDocument();
  expect(within(card).getByText(VIEW.recommendation.reason)).toBeInTheDocument();

  // "Choose another" opens a short list; picking one changes the download.
  await user.click(screen.getByRole("button", { name: "Choose another" }));
  await user.click(screen.getByRole("radio", { name: /Qwen3\.5 2B/ }));
  await user.click(screen.getByRole("button", { name: "Download Qwen3.5 2B" }));
  await waitFor(() => {
    expect(commands.startModelDownload).toHaveBeenCalledWith("qwen3.5-2b-q4km");
  });
  expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("Downloading Qwen3.5 2B");
});

async function toDownload() {
  const user = userEvent.setup();
  render(<FirstRun onDone={() => undefined} initialStep="hardware" />);
  await user.click(await screen.findByRole("button", { name: "Download Qwen3.5 4B" }));
  await waitFor(() => {
    expect(commands.startModelDownload).toHaveBeenCalledWith("qwen3.5-4b-q4km");
  });
  return user;
}

test("download shows size, speed and time left, and can pause", async () => {
  const user = await toDownload();
  emitDownload({ downloaded: 1 * GB, bytesPerSec: 10 * 1024 * 1024 });
  expect(screen.getByText("1.0 GB of 2.6 GB")).toBeInTheDocument();
  expect(screen.getByText("10 MB/s")).toBeInTheDocument();
  // (2.55 - 1.0) GB at 10 MB/s is about 160 s.
  expect(screen.getByText("About 3 minutes left")).toBeInTheDocument();
  expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "39");

  await user.click(screen.getByRole("button", { name: "Pause" }));
  expect(commands.cancelModelDownload).toHaveBeenCalled();
  emitDownload({ downloaded: 1 * GB, state: "paused" });
  expect(screen.getByText(/Paused/)).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Resume" }));
  expect(commands.startModelDownload).toHaveBeenCalledTimes(2);
  expect(commands.startModelDownload).toHaveBeenLastCalledWith("qwen3.5-4b-q4km");

  // Done moves on to the updates question.
  emitDownload({ downloaded: 2740937888, state: "done" });
  expect(
    await screen.findByRole("heading", { name: "Check for updates automatically?" }),
  ).toBeInTheDocument();
});

test("download error explains and offers Try again", async () => {
  const user = await toDownload();
  const diskFull =
    "There is not enough free space on this drive. Qwen3.5 4B needs about 2.6 GB of free space and this drive has 1.0 GB. Free up some space, then try again.";
  emitDownload({ downloaded: 0, state: "error", message: diskFull });
  const alert = screen.getByRole("alert");
  expect(alert).toHaveTextContent("needs about 2.6 GB of free space");
  // No terminal or code shown.
  expect(document.querySelector("pre, code, kbd")).toBeNull();
  expect(alert).not.toHaveTextContent(/terminal|command|error code|os error/i);
  await user.click(screen.getByRole("button", { name: "Try again" }));
  expect(commands.startModelDownload).toHaveBeenCalledTimes(2);
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

test("a download that cannot start says why", async () => {
  vi.mocked(commands.startModelDownload).mockRejectedValue({
    kind: "database",
    message:
      "Your notebook could not be read or saved just now. Try again in a moment. If it keeps happening, close the app and open it again.",
  });
  await toDownload();
  expect(await screen.findByRole("alert")).toHaveTextContent(/could not be read or saved/);
  expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
});

test("updates step defaults to off", async () => {
  const user = userEvent.setup();
  render(<FirstRun onDone={() => undefined} initialStep="updates" />);
  const toggle = screen.getByRole("switch", { name: "Check for updates automatically" });
  expect(toggle).not.toBeChecked();
  await user.click(screen.getByRole("button", { name: "Continue" }));
  expect(commands.setUpdateChecks).toHaveBeenCalledWith(false);
  expect(await screen.findByRole("heading", { name: "A quick speed check" })).toBeInTheDocument();
});

test("calibration can be skipped", async () => {
  const user = userEvent.setup();
  const onDone = vi.fn();
  vi.mocked(commands.runCalibration).mockReturnValue(new Promise(() => undefined));
  render(<FirstRun onDone={onDone} initialStep="calibrate" />);
  await user.click(await screen.findByRole("button", { name: "Skip" }));
  expect(commands.cancelCalibration).toHaveBeenCalled();
  expect(onDone).toHaveBeenCalled();
});

test("calibration on the processor says replies will be slower", async () => {
  const user = userEvent.setup();
  const onDone = vi.fn();
  vi.mocked(commands.runCalibration).mockResolvedValue({
    tokensPerSec: 12,
    tokens: 64,
    millis: 5400,
    cpuOnly: true,
  });
  render(<FirstRun onDone={onDone} initialStep="calibrate" />);
  expect(
    await screen.findByText("Running on the processor. Replies will be slower."),
  ).toBeInTheDocument();
  expect(screen.getByText(/about 9 words a second/)).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Start writing" }));
  expect(onDone).toHaveBeenCalled();
});

test("an engine blocked by antivirus explains and offers Try again", async () => {
  const user = userEvent.setup();
  const blocked =
    "Nart could not start the part of the app that runs models. Antivirus software may have moved or blocked it. Open your antivirus, restore or allow the file named llama-server from the Nart folder, then try again. If that does not help, reinstall Nart.";
  vi.mocked(commands.runCalibration).mockRejectedValueOnce({
    kind: "engine_blocked",
    message: blocked,
  });
  vi.mocked(commands.runCalibration).mockResolvedValueOnce({
    tokensPerSec: 40,
    tokens: 64,
    millis: 2000,
    cpuOnly: false,
  });
  vi.mocked(commands.retryEngine).mockResolvedValue(undefined);
  render(<FirstRun onDone={() => undefined} initialStep="calibrate" />);
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent(/Antivirus software may have moved or blocked it/);
  expect(document.querySelector("pre, code, kbd")).toBeNull();
  await user.click(screen.getByRole("button", { name: "Try again" }));
  expect(commands.retryEngine).toHaveBeenCalled();
  expect(await screen.findByText(/about 30 words a second/)).toBeInTheDocument();
});

test("finishing lands on a new page with starter prompts", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.appStatus)
    .mockResolvedValueOnce({ kind: "needs_setup", message: null })
    .mockResolvedValue({ kind: "ready", message: null });
  vi.mocked(commands.runCalibration).mockResolvedValue({
    tokensPerSec: 30,
    tokens: 64,
    millis: 2500,
    cpuOnly: false,
  });
  render(<App />);
  await user.click(await screen.findByRole("button", { name: "Get started" }));
  await user.click(await screen.findByRole("button", { name: "Download Qwen3.5 4B" }));
  await waitFor(() => {
    expect(commands.startModelDownload).toHaveBeenCalled();
  });
  emitDownload({ downloaded: 2740937888, state: "done" });
  await user.click(await screen.findByRole("button", { name: "Continue" }));
  await user.click(await screen.findByRole("button", { name: "Start writing" }));
  expect(await screen.findByRole("heading", { name: "A blank page" })).toBeInTheDocument();
  expect(screen.getAllByRole("button", { name: /^Start with:/ })).toHaveLength(3);
});

test("the key-missing status shows the recovery screen, not first run", async () => {
  vi.mocked(commands.appStatus).mockResolvedValue({ kind: "key_missing", message: null });
  render(<App />);
  expect(await screen.findByRole("button", { name: "Start fresh" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Get started" })).not.toBeInTheDocument();
});

test("each new step moves focus to its heading", async () => {
  const user = userEvent.setup();
  render(<FirstRun onDone={() => undefined} />);
  await user.click(screen.getByRole("button", { name: "Get started" }));
  const heading = await screen.findByRole("heading", { name: "What this PC can run" });
  expect(heading).toHaveFocus();
  expect(document.body).not.toHaveFocus();
});

test("download progress and phases are announced politely", async () => {
  const user = await toDownload();
  const region = () => document.getElementById("setup-announce");
  expect(region()).toHaveAttribute("aria-live", "polite");
  emitDownload({ downloaded: 0, bytesPerSec: 0 });
  expect(region()).toHaveTextContent("Connecting to the download server.");
  // Progress is read out in 10 percent steps only.
  emitDownload({ downloaded: 0.31 * 2740937888, bytesPerSec: 9e6 });
  expect(region()).toHaveTextContent("30 percent downloaded.");
  emitDownload({ downloaded: 0.35 * 2740937888, bytesPerSec: 9e6 });
  expect(region()).toHaveTextContent("30 percent downloaded.");
  await user.click(screen.getByRole("button", { name: "Pause" }));
  expect(region()).toHaveTextContent("Pausing the download.");
  emitDownload({ downloaded: 0.35 * 2740937888, state: "paused" });
  expect(region()).toHaveTextContent(/Download paused/);
  await user.click(screen.getByRole("button", { name: "Resume" }));
  emitDownload({ downloaded: 2740937888, bytesPerSec: 9e6 });
  expect(region()).toHaveTextContent("Download complete. Checking the file.");
  emitDownload({ downloaded: 2740937888, state: "done" });
  expect(region()).toHaveTextContent("Download finished.");
  expect(
    await screen.findByRole("heading", { name: "Check for updates automatically?" }),
  ).toHaveFocus();
});

test("choosing another model after a pause deletes the unfinished file", async () => {
  const user = await toDownload();
  emitDownload({ downloaded: 400 * 1024 * 1024, state: "paused" });
  await user.click(screen.getByRole("button", { name: "Choose another model" }));
  expect(commands.discardPartialDownload).toHaveBeenCalledWith("qwen3.5-4b-q4km");
  expect(await screen.findByRole("heading", { name: "What this PC can run" })).toBeInTheDocument();
});

test("a notebook that cannot open offers Try again", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.appStatus)
    .mockResolvedValueOnce({
      kind: "cannot_open",
      message: "Your notebook could not be opened just now. Try again in a moment.",
    })
    .mockResolvedValue({ kind: "needs_setup", message: null });
  render(<App />);
  await user.click(await screen.findByRole("button", { name: "Try again" }));
  expect(commands.appStatus).toHaveBeenCalledTimes(2);
  expect(await screen.findByRole("button", { name: "Get started" })).toBeInTheDocument();
});
