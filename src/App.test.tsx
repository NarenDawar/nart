import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

vi.mock("./ipc/bindings", () => ({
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
    listConversations: vi.fn(),
    listProjects: vi.fn(),
    getThread: vi.fn(),
    pageRoom: vi.fn(),
    engineStatus: vi.fn(),
    getSettings: vi.fn(),
    updateSettings: vi.fn(),
    networkLog: vi.fn(),
    deleteAllData: vi.fn(),
    exportAll: vi.fn(),
    hardwareReport: vi.fn(),
    libraryView: vi.fn(),
    listPresets: vi.fn(),
    remoteStatus: vi.fn(),
    keyMode: vi.fn(),
    listCompares: vi.fn(),
    getCompare: vi.fn(),
    keepChatting: vi.fn(),
    getPageModel: vi.fn(),
    getPagePreset: vi.fn(),
    webAvailable: vi.fn(),
    availableUpdate: vi.fn(),
    summonStatus: vi.fn(),
    setSummonShortcut: vi.fn(),
    aboutView: vi.fn(),
    addAboutFact: vi.fn(),
    updateAboutFact: vi.fn(),
    deleteAboutFact: vi.fn(),
    setAboutEnabled: vi.fn(),
  },
  events: {
    engineDownload: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    netActivity: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    connectionsStatus: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    chatStream: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    setupDownload: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    compareStream: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    updateProgress: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    summonShown: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(), save: vi.fn() }));

import App from "./App";
import { commands } from "./ipc/bindings";

beforeEach(() => {
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.appStatus).mockResolvedValue({ kind: "ready", message: null });
  vi.mocked(commands.listConversations).mockResolvedValue([]);
  vi.mocked(commands.listProjects).mockResolvedValue([]);
  vi.mocked(commands.pageRoom).mockResolvedValue({ room: 3000, limit: 3000 });
  vi.mocked(commands.webAvailable).mockResolvedValue({
    available: false,
    provider: "DuckDuckGo",
  });
  vi.mocked(commands.engineStatus).mockResolvedValue({
    phase: "ready",
    message: null,
    cpuOnly: false,
    blocked: false,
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
  vi.mocked(commands.networkLog).mockResolvedValue([]);
  vi.mocked(commands.keyMode).mockResolvedValue({ passphrase: false });
  vi.mocked(commands.libraryView).mockResolvedValue({ catalog: [], installed: [], modelDir: "" });
  vi.mocked(commands.listPresets).mockResolvedValue([]);
  vi.mocked(commands.remoteStatus).mockResolvedValue(null);
  vi.mocked(commands.listCompares).mockResolvedValue([]);
  vi.mocked(commands.availableUpdate).mockResolvedValue(null);
  vi.mocked(commands.aboutView).mockResolvedValue({
    enabled: true,
    facts: [],
    maxFacts: 25,
    maxChars: 160,
  });
  vi.mocked(commands.summonStatus).mockResolvedValue({
    shortcut: "Alt+Shift+Space",
    active: true,
  });
});

async function deleteEverything(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: "Settings" }));
  await user.click(await screen.findByRole("button", { name: "Delete all data" }));
  const dialog = await screen.findByRole("alertdialog");
  await user.type(within(dialog).getByRole("textbox", { name: /Type DELETE/ }), "DELETE");
  await user.click(within(dialog).getByRole("button", { name: "Delete everything" }));
}

test("after a delete the notebook starts over, re-checks, and shows what was left undone", async () => {
  const user = userEvent.setup();
  const notice = "Your pages and the key are deleted. The downloaded models could not be removed.";
  vi.mocked(commands.deleteAllData).mockResolvedValue({ notice });
  render(<App />);
  await screen.findByRole("button", { name: "Settings" });
  const listCalls = vi.mocked(commands.listConversations).mock.calls.length;
  const statusCalls = vi.mocked(commands.appStatus).mock.calls.length;

  // Setup is what comes next, since no model is installed any more.
  vi.mocked(commands.appStatus).mockResolvedValue({ kind: "needs_setup", message: null });
  vi.mocked(commands.hardwareReport).mockReturnValue(new Promise(() => undefined));
  await deleteEverything(user);

  expect(await screen.findByText(notice)).toBeInTheDocument();
  expect(vi.mocked(commands.appStatus).mock.calls.length).toBeGreaterThan(statusCalls);
  // The old page list is gone with the old notebook.
  expect(screen.queryByRole("navigation", { name: "Pages" })).not.toBeInTheDocument();
  expect(vi.mocked(commands.listConversations).mock.calls.length).toBe(listCalls);

  await user.click(screen.getByRole("button", { name: "Dismiss" }));
  expect(screen.queryByText(notice)).not.toBeInTheDocument();
});

test("when the notebook stays, it is remounted with a fresh page list", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.deleteAllData).mockResolvedValue({ notice: null });
  render(<App />);
  await screen.findByRole("button", { name: "Settings" });
  const listCalls = vi.mocked(commands.listConversations).mock.calls.length;
  await deleteEverything(user);
  await vi.waitFor(() => {
    expect(vi.mocked(commands.listConversations).mock.calls.length).toBeGreaterThan(listCalls);
  });
  expect(screen.queryByText(/could not be removed/)).not.toBeInTheDocument();
});

test("Compare opens from the sidebar, and keep chatting opens the new page", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.listConversations).mockResolvedValue([
    {
      id: 55,
      title: "Tides for a ten year old",
      createdAt: 1,
      updatedAt: 1,
      modelId: null,
      activeLeafId: null,
      pinned: false,
      projectId: null,
    },
  ]);
  const reveal = { nameA: "Zephyr Quill 7B", nameB: "Orchid Lantern 3B", verdict: "a" as const };
  vi.mocked(commands.listCompares).mockResolvedValue([
    { id: 7, prompt: "Explain tides", createdAt: 1, voted: true, reveal },
  ]);
  vi.mocked(commands.getCompare).mockResolvedValue({
    id: 7,
    prompt: "Explain tides",
    answerA: "One.",
    answerB: "Two.",
    statusA: "done",
    statusB: "done",
    canVote: false,
    reveal,
  });
  vi.mocked(commands.keepChatting).mockResolvedValue(55);
  vi.mocked(commands.getThread).mockReturnValue(new Promise(() => undefined));
  vi.mocked(commands.getPageModel).mockReturnValue(new Promise(() => undefined));
  vi.mocked(commands.getPagePreset).mockReturnValue(new Promise(() => undefined));
  render(<App />);

  await user.click(await screen.findByRole("button", { name: "Compare" }));
  expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("Compare");
  expect(screen.getByRole("button", { name: "Compare" })).toHaveAttribute("aria-current", "page");

  await user.click(await screen.findByRole("button", { name: /^Explain tides/ }));
  await user.click(
    await screen.findByRole("button", { name: "Keep chatting with Zephyr Quill 7B" }),
  );
  expect(commands.keepChatting).toHaveBeenCalledWith(7, "a");
  await vi.waitFor(() => {
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("Tides for a ten year old");
  });
});

test("Compare sends someone without two models to Settings, at Models", async () => {
  const user = userEvent.setup();
  // jsdom has no scrolling; Settings scrolls to the section it opens at.
  const scrollIntoView = vi.fn();
  Element.prototype.scrollIntoView = scrollIntoView;
  render(<App />);
  await user.click(await screen.findByRole("button", { name: "Compare" }));
  await user.click(await screen.findByRole("button", { name: "Open Models in Settings" }));
  expect(scrollIntoView).toHaveBeenCalled();
  expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("Settings");
  expect(screen.getByRole("button", { name: "Settings" })).toHaveAttribute("aria-current", "page");
});

test("a notebook whose key does not match goes to the recovery screen", async () => {
  vi.mocked(commands.appStatus).mockResolvedValue({ kind: "wrong_key", message: null });
  render(<App />);
  expect(await screen.findByRole("heading", { level: 1 })).toHaveTextContent(/unlock/i);
  expect(screen.getByText(/doesn.t match this notebook/i)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Start fresh" })).toBeInTheDocument();
});

test("Ctrl+P on Settings is prevented and never prints", async () => {
  const user = userEvent.setup();
  const print = vi.spyOn(window, "print").mockImplementation(() => undefined);
  render(<App />);
  await user.click(await screen.findByRole("button", { name: "Settings" }));

  const event = new KeyboardEvent("keydown", {
    key: "p",
    ctrlKey: true,
    cancelable: true,
    bubbles: true,
  });
  window.dispatchEvent(event);

  expect(event.defaultPrevented).toBe(true);
  expect(print).not.toHaveBeenCalled();
  print.mockRestore();
});
