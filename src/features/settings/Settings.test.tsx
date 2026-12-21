import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { SettingsView } from "../../ipc/bindings";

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
    getSettings: vi.fn(),
    updateSettings: vi.fn(),
    networkLog: vi.fn(),
    exportAll: vi.fn(),
    deleteAllData: vi.fn(),
    libraryView: vi.fn(),
    listPresets: vi.fn(),
    remoteStatus: vi.fn(),
    keyMode: vi.fn(),
    betaHardwareReport: vi.fn(),
    summonStatus: vi.fn(),
    setSummonShortcut: vi.fn(),
    aboutView: vi.fn(),
    addAboutFact: vi.fn(),
    updateAboutFact: vi.fn(),
    deleteAboutFact: vi.fn(),
    setAboutEnabled: vi.fn(),
    listMicrophones: vi.fn(),
    speechModelStatus: vi.fn(),
    downloadSpeechModel: vi.fn(),
    cancelSpeechModelDownload: vi.fn(),
  },
  events: {
    engineDownload: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    netActivity: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    connectionsStatus: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    setupDownload: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    voiceModelDownload: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(), save: vi.fn() }));

import { commands } from "../../ipc/bindings";
import { Settings } from "./Settings";
import type { UpdateState } from "./useUpdate";

const UPDATE_STUB: UpdateState = {
  available: null,
  checking: false,
  result: null,
  error: null,
  installing: false,
  progress: null,
  check: () => undefined,
  install: () => undefined,
};

const BASE: SettingsView = {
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
};

/** Every field null: the patch leaves it alone. */
const NONE = {
  theme: null,
  textSize: null,
  readingWidth: null,
  updateChecks: null,
  showAdvanced: null,
  toolsEnabled: null,
  contextOverride: null,
  searxngUrl: null,
  voiceInputDevice: null,
  voiceReadVoice: null,
  voiceReadRate: null,
};

/** What the fake backend has saved; each patch is merged into it. */
let saved: SettingsView = BASE;

function seed(view: SettingsView) {
  saved = view;
  vi.mocked(commands.getSettings).mockResolvedValue(view);
}

beforeEach(() => {
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.betaHardwareReport).mockResolvedValue("");
  seed(BASE);
  vi.mocked(commands.networkLog).mockResolvedValue([]);
  vi.mocked(commands.libraryView).mockResolvedValue({ catalog: [], installed: [], modelDir: "" });
  vi.mocked(commands.listPresets).mockResolvedValue([]);
  vi.mocked(commands.remoteStatus).mockResolvedValue(null);
  vi.mocked(commands.keyMode).mockResolvedValue({ passphrase: false });
  vi.mocked(commands.summonStatus).mockResolvedValue({
    shortcut: "Alt+Shift+Space",
    active: true,
  });
  vi.mocked(commands.aboutView).mockResolvedValue({
    enabled: true,
    facts: [],
    maxFacts: 25,
    maxChars: 160,
  });
  vi.mocked(commands.listMicrophones).mockResolvedValue([
    "Headset Microphone",
    "Microphone Array",
  ]);
  vi.mocked(commands.speechModelStatus).mockResolvedValue({
    installed: true,
    sizeBytes: 59_707_625,
    downloading: false,
  });
  vi.mocked(commands.downloadSpeechModel).mockResolvedValue(null);
  vi.mocked(commands.cancelSpeechModelDownload).mockResolvedValue(null);
  vi.mocked(commands.updateSettings).mockImplementation((patch) => {
    const { contextOverride, searxngUrl, ...rest } = patch;
    const set = Object.fromEntries(Object.entries(rest).filter(([, v]) => v !== null));
    saved = { ...saved, ...set };
    // 0 means automatic, which comes back as null.
    if (contextOverride !== null) saved = { ...saved, contextOverride: contextOverride || null };
    if (searxngUrl !== null) {
      saved = { ...saved, searxngUrl: searxngUrl === "" ? null : searxngUrl };
    }
    return Promise.resolve(saved);
  });
  for (const a of ["data-theme", "data-text-size", "data-reading-width"])
    document.documentElement.removeAttribute(a);
});

test("advanced settings are hidden until Show advanced is on", async () => {
  const user = userEvent.setup();
  render(<Settings onDeleted={() => undefined} />);

  const toggle = await screen.findByRole("switch", { name: "Show advanced settings" });
  expect(toggle).not.toBeChecked();
  expect(screen.queryByLabelText(/Context size/)).not.toBeInTheDocument();

  await user.click(toggle);
  expect(commands.updateSettings).toHaveBeenCalledWith({ ...NONE, showAdvanced: true });
  const field = await screen.findByRole("spinbutton", { name: /Context size/ });
  expect(field).toBeInTheDocument();
  // Honest about the automatic size and when a change applies.
  expect(screen.getByText(/fits this computer.s memory, up to 32768/)).toBeInTheDocument();
  expect(screen.getByText(/next time the model loads/i)).toBeInTheDocument();
  expect(screen.queryByText(/reopen/i)).not.toBeInTheDocument();

  await user.click(screen.getByRole("switch", { name: "Show advanced settings" }));
  expect(commands.updateSettings).toHaveBeenLastCalledWith({ ...NONE, showAdvanced: false });
  expect(screen.queryByRole("spinbutton", { name: /Context size/ })).not.toBeInTheDocument();
});

test("a saved context size comes back and can be changed or cleared", async () => {
  const user = userEvent.setup();
  seed({ ...BASE, showAdvanced: true, contextOverride: 16384 });
  render(<Settings onDeleted={() => undefined} />);
  const field = await screen.findByRole("spinbutton", { name: /Context size/ });
  expect(field).toHaveValue(16384);

  await user.clear(field);
  await user.type(field, "8192");
  await user.click(screen.getByRole("button", { name: "Save size" }));
  expect(commands.updateSettings).toHaveBeenLastCalledWith({ ...NONE, contextOverride: 8192 });

  await user.click(screen.getByRole("button", { name: "Use automatic" }));
  expect(commands.updateSettings).toHaveBeenLastCalledWith({ ...NONE, contextOverride: 0 });
});

test("a size outside the allowed range is refused before it is sent", async () => {
  const user = userEvent.setup();
  seed({ ...BASE, showAdvanced: true });
  render(<Settings onDeleted={() => undefined} />);
  const field = await screen.findByRole("spinbutton", { name: /Context size/ });
  await user.type(field, "100");
  await user.click(screen.getByRole("button", { name: "Save size" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(/between 2048 and 131072/);
  expect(commands.updateSettings).not.toHaveBeenCalled();
});

test("appearance choices are saved and applied at once", async () => {
  const user = userEvent.setup();
  render(<Settings onDeleted={() => undefined} />);
  await user.click(await screen.findByRole("radio", { name: "Dark" }));
  expect(commands.updateSettings).toHaveBeenLastCalledWith({ ...NONE, theme: "dark" });
  await vi.waitFor(() => {
    expect(document.documentElement.dataset["theme"]).toBe("dark");
  });
  await user.click(screen.getByRole("radio", { name: "Large" }));
  expect(commands.updateSettings).toHaveBeenLastCalledWith({ ...NONE, textSize: "large" });
  await user.click(screen.getByRole("radio", { name: "Wide" }));
  expect(commands.updateSettings).toHaveBeenLastCalledWith({ ...NONE, readingWidth: "wide" });
  await vi.waitFor(() => {
    expect(document.documentElement.dataset["textSize"]).toBe("large");
    expect(document.documentElement.dataset["readingWidth"]).toBe("wide");
  });
});

test("update checks are off by default and the switch saves", async () => {
  const user = userEvent.setup();
  render(<Settings onDeleted={() => undefined} update={UPDATE_STUB} />);
  const sw = await screen.findByRole("switch", { name: "Check for updates automatically" });
  expect(sw).not.toBeChecked();
  await user.click(sw);
  expect(commands.updateSettings).toHaveBeenLastCalledWith({ ...NONE, updateChecks: true });
});

test("a failed save says so and puts the control back", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.updateSettings).mockRejectedValue({
    kind: "database",
    message:
      "Your notebook could not be read or saved just now. Try again in a moment. If it keeps happening, close the app and open it again.",
  });
  render(<Settings onDeleted={() => undefined} update={UPDATE_STUB} />);
  const sw = await screen.findByRole("switch", { name: "Check for updates automatically" });
  await user.click(sw);
  expect(await screen.findByRole("alert")).toHaveTextContent(/could not be read or saved/);
  expect(sw).not.toBeChecked();
});

test("privacy explains what encryption protects against and what it does not", async () => {
  render(<Settings onDeleted={() => undefined} />);
  await screen.findByRole("switch", { name: "Show advanced settings" });
  expect(screen.getByRole("heading", { name: "How your pages are protected" })).toBeInTheDocument();
  expect(screen.getByText(/lost or stolen/i)).toBeInTheDocument();
  expect(screen.getByText(/unlocked Windows account/i)).toBeInTheDocument();
  expect(screen.getByText(/malware running as you/i)).toBeInTheDocument();
});

test("the tools switch saves turning tools off", async () => {
  const user = userEvent.setup();
  render(<Settings onDeleted={() => undefined} />);
  const sw = await screen.findByRole("switch", { name: "Let the model use tools" });
  expect(sw).toBeChecked();
  await user.click(sw);
  expect(commands.updateSettings).toHaveBeenLastCalledWith({ ...NONE, toolsEnabled: false });
});

test("saves a SearXNG address", async () => {
  const user = userEvent.setup();
  render(<Settings onDeleted={() => undefined} />);
  const field = await screen.findByRole("textbox", { name: "Your own SearXNG server" });
  expect(field).toHaveValue("");
  await user.type(field, "http://localhost:8888");
  await user.click(screen.getByRole("button", { name: "Save address" }));
  expect(commands.updateSettings).toHaveBeenLastCalledWith({
    ...NONE,
    searxngUrl: "http://localhost:8888",
  });
  expect(await screen.findByText("Saved.")).toBeInTheDocument();
});

test("the Voice section lists microphones and saves a choice", async () => {
  const user = userEvent.setup();
  render(<Settings onDeleted={() => undefined} />);
  expect(await screen.findByRole("heading", { name: "Voice" })).toBeInTheDocument();
  const mic = await screen.findByLabelText("Microphone");
  expect(screen.getByRole("option", { name: "System default" })).toBeInTheDocument();
  expect(await screen.findByRole("option", { name: "Headset Microphone" })).toBeInTheDocument();
  expect(screen.getByRole("option", { name: "Microphone Array" })).toBeInTheDocument();
  await user.selectOptions(mic, "Headset Microphone");
  expect(commands.updateSettings).toHaveBeenLastCalledWith({
    ...NONE,
    voiceInputDevice: "Headset Microphone",
  });
  expect(await screen.findByText("Installed · 60 MB")).toBeInTheDocument();
  expect(screen.getByText("1.0×")).toBeInTheDocument();
});

test("reading voice lists local voices, speed saves, and Test voice reads the sample", async () => {
  const user = userEvent.setup();
  const voice = {
    name: "Microsoft Zira",
    lang: "en-US",
    localService: true,
  } as SpeechSynthesisVoice;
  const remote = {
    name: "Cloud Voice",
    lang: "en-US",
    localService: false,
  } as SpeechSynthesisVoice;
  const speak = vi.fn();
  const synth = {
    speak,
    cancel: vi.fn(),
    getVoices: () => [voice, remote],
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  };
  Object.defineProperty(window, "speechSynthesis", { configurable: true, value: synth });
  class Utterance {
    text: string;
    voice: SpeechSynthesisVoice | null = null;
    rate = 1;
    onend: (() => void) | null = null;
    onerror: (() => void) | null = null;
    constructor(text: string) {
      this.text = text;
    }
  }
  vi.stubGlobal("SpeechSynthesisUtterance", Utterance);
  try {
    render(<Settings onDeleted={() => undefined} />);
    const picker = await screen.findByLabelText("Reading voice");
    expect(screen.getByRole("option", { name: "Automatic" })).toBeInTheDocument();
    expect(screen.getByRole("option", { name: "Microsoft Zira" })).toBeInTheDocument();
    expect(screen.queryByRole("option", { name: "Cloud Voice" })).not.toBeInTheDocument();

    await user.selectOptions(picker, "Microsoft Zira");
    expect(commands.updateSettings).toHaveBeenLastCalledWith({
      ...NONE,
      voiceReadVoice: "Microsoft Zira",
    });
    await waitFor(() => {
      expect(picker).toHaveValue("Microsoft Zira");
    });

    fireEvent.change(screen.getByLabelText("Reading speed"), { target: { value: "1.5" } });
    expect(commands.updateSettings).toHaveBeenLastCalledWith({
      ...NONE,
      voiceReadRate: 1.5,
    });
    expect(await screen.findByText("1.5×")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Test voice" }));
    expect(speak).toHaveBeenCalledWith(
      expect.objectContaining({
        text: "This is how Nart sounds when it reads a reply.",
        rate: 1.5,
        voice,
      }),
    );
  } finally {
    Reflect.deleteProperty(window, "speechSynthesis");
    vi.unstubAllGlobals();
  }
});

test("Use DuckDuckGo clears the address", async () => {
  const user = userEvent.setup();
  seed({ ...BASE, searxngUrl: "http://localhost:8888/" });
  render(<Settings onDeleted={() => undefined} />);
  const field = await screen.findByRole("textbox", { name: "Your own SearXNG server" });
  expect(field).toHaveValue("http://localhost:8888/");
  await user.click(screen.getByRole("button", { name: "Use DuckDuckGo" }));
  expect(commands.updateSettings).toHaveBeenLastCalledWith({ ...NONE, searxngUrl: "" });
  await vi.waitFor(() => {
    expect(field).toHaveValue("");
  });
});
