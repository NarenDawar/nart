import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { LibraryView, SetupDownload } from "../../ipc/bindings";

// A fake `setup://download` bus.
const bus = vi.hoisted(() => ({ handler: null as null | ((e: { payload: unknown }) => void) }));

vi.mock("../../ipc/bindings", () => ({
  commands: {
    libraryView: vi.fn(),
    downloadLibraryModel: vi.fn(),
    cancelModelDownload: vi.fn(),
    discardPartialDownload: vi.fn(),
    deleteModel: vi.fn(),
    setDefaultModel: vi.fn(),
    setModelDir: vi.fn(),
    hfSearch: vi.fn(),
    hfFiles: vi.fn(),
    hfDownload: vi.fn(),
  },
  events: {
    setupDownload: {
      listen: vi.fn((cb: (e: { payload: unknown }) => void) => {
        bus.handler = cb;
        return Promise.resolve(() => undefined);
      }),
    },
  },
}));

const emit = (p: SetupDownload) => {
  act(() => {
    bus.handler?.({ payload: p });
  });
};
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(), save: vi.fn() }));

import { commands } from "../../ipc/bindings";
import { Library } from "./Library";

const GB = 1024 ** 3;

function card(
  id: string,
  name: string,
  badge: "runs_well" | "runs_slowly" | "too_big",
  badgeLabel: string,
  speed: number | null,
  installed = false,
) {
  return {
    model: {
      id,
      name,
      blurb: `${name} blurb.`,
      sizeBytes: 3 * GB,
      license: "Apache-2.0",
      paramsB: 4,
      seesPictures: false,
      addonBytes: null,
    },
    badge,
    badgeLabel,
    estTokensPerSec: speed,
    installed,
  };
}

const VIEW: LibraryView = {
  catalog: [
    card("qwen3.5-4b-q4km", "Qwen3.5 4B", "runs_well", "Runs well", 31.2, true),
    card("qwen3.5-9b-q4km", "Qwen3.5 9B", "runs_slowly", "Runs, but slowly", 13.9),
    card("qwen3.5-27b-q4km", "Qwen3.5 27B", "too_big", "Too big for this PC", null),
  ],
  installed: [
    {
      id: 1,
      name: "Qwen3.5 4B",
      file: "Qwen3.5-4B-Q4_K_M.gguf",
      repo: "unsloth/Qwen3.5-4B-GGUF",
      quant: "Q4_K_M",
      sizeBytes: 2.6 * GB,
      license: "Apache-2.0",
      installedAt: Date.now() - 9 * 86_400_000,
      lastUsed: Date.now() - 2 * 3_600_000,
      isDefault: true,
      filePresent: true,
      seesPictures: false,
      addonReady: false,
      addonBytes: null,
    },
    {
      id: 2,
      name: "Qwen3.5 2B",
      file: "Qwen3.5-2B-Q4_K_M.gguf",
      repo: "unsloth/Qwen3.5-2B-GGUF",
      quant: "Q4_K_M",
      sizeBytes: 1.2 * GB,
      license: "Apache-2.0",
      installedAt: Date.now() - 9 * 86_400_000,
      lastUsed: null,
      isDefault: false,
      filePresent: true,
      seesPictures: false,
      addonReady: false,
      addonBytes: null,
    },
  ],
  modelDir: "C:/Users/me/AppData/Local/localchat/models",
};

beforeEach(() => {
  bus.handler = null;
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.libraryView).mockResolvedValue(structuredClone(VIEW));
  vi.mocked(commands.downloadLibraryModel).mockResolvedValue(null);
  vi.mocked(commands.deleteModel).mockResolvedValue(null);
  vi.mocked(commands.hfSearch).mockResolvedValue([]);
});

test("library shows fit badges with plain labels", async () => {
  render(<Library />);
  const list = await screen.findByRole("list", { name: "Models you can download" });
  expect(within(list).getByText("Runs well")).toBeInTheDocument();
  expect(within(list).getByText("Runs, but slowly")).toBeInTheDocument();
  expect(within(list).getByText("Too big for this PC")).toBeInTheDocument();
  // The estimated speed, in words, beside the badge that has one.
  expect(within(list).getByText(/about 10 words a second/)).toBeInTheDocument();
  expect(screen.queryByText(/runs_well|too_big/)).not.toBeInTheDocument();
  // Size and license on every entry.
  expect(within(list).getAllByText("3.0 GB")).toHaveLength(3);
  expect(within(list).getAllByText(/Apache-2\.0/).length).toBeGreaterThan(0);
});

test("too big models cannot be downloaded without a warning", async () => {
  const user = userEvent.setup();
  render(<Library />);
  await user.click(await screen.findByRole("button", { name: "Download Qwen3.5 27B" }));
  expect(commands.downloadLibraryModel).not.toHaveBeenCalled();
  const warning = await screen.findByRole("group", { name: "Qwen3.5 27B is too big for this PC" });
  expect(warning).toHaveTextContent(/may not load at all/);

  // Stepping back leaves nothing downloaded.
  await user.click(within(warning).getByRole("button", { name: "Cancel" }));
  expect(commands.downloadLibraryModel).not.toHaveBeenCalled();

  await user.click(screen.getByRole("button", { name: "Download Qwen3.5 27B" }));
  await user.click(screen.getByRole("button", { name: "Download anyway" }));
  expect(commands.downloadLibraryModel).toHaveBeenCalledWith("qwen3.5-27b-q4km");
});

test("the too-big warning takes focus, and Cancel gives it back", async () => {
  const user = userEvent.setup();
  render(<Library />);
  const download = await screen.findByRole("button", { name: "Download Qwen3.5 27B" });
  await user.click(download);
  const warning = screen.getByRole("group", { name: "Qwen3.5 27B is too big for this PC" });
  // Entering the group reads its warning too.
  expect(warning).toHaveAccessibleDescription(/may not load at all/);
  expect(within(warning).getByRole("button", { name: "Cancel" })).toHaveFocus();
  await user.keyboard("{Enter}");
  expect(screen.queryByRole("group", { name: /too big/ })).not.toBeInTheDocument();
  expect(download).toHaveFocus();
  expect(commands.downloadLibraryModel).not.toHaveBeenCalled();
});

test("a model that fits downloads at once", async () => {
  const user = userEvent.setup();
  render(<Library />);
  await user.click(await screen.findByRole("button", { name: "Download Qwen3.5 9B" }));
  expect(commands.downloadLibraryModel).toHaveBeenCalledWith("qwen3.5-9b-q4km");
});

test("while one download runs, no other can start", async () => {
  render(<Library />);
  const other = await screen.findByRole("button", { name: "Download Qwen3.5 27B" });
  await vi.waitFor(() => {
    expect(bus.handler).not.toBeNull();
  });
  emit({
    modelId: "qwen3.5-9b-q4km",
    downloaded: GB,
    total: 3 * GB,
    bytesPerSec: 10 * 1024 * 1024,
    state: "running",
    message: null,
  });
  expect(other).toBeDisabled();
  expect(screen.getByRole("progressbar", { name: "Downloading Qwen3.5 9B" })).toBeInTheDocument();
  expect(screen.getByText(/one download at a time/i)).toBeInTheDocument();
});

test("deleting an installed model asks first", async () => {
  const user = userEvent.setup();
  render(<Library />);
  await user.click(await screen.findByRole("button", { name: "Delete Qwen3.5 2B" }));
  expect(commands.deleteModel).not.toHaveBeenCalled();
  const dialog = await screen.findByRole("alertdialog", { name: "Delete Qwen3.5 2B?" });
  await user.click(within(dialog).getByRole("button", { name: "Delete model" }));
  expect(commands.deleteModel).toHaveBeenCalledWith(2);
});

test("the default model cannot be deleted and says why", async () => {
  render(<Library />);
  expect(await screen.findByRole("button", { name: "Delete Qwen3.5 4B" })).toBeDisabled();
  expect(screen.getByText(/default model can.t be deleted/i)).toBeInTheDocument();
});

test("a refused delete shows the plain reason", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.deleteModel).mockRejectedValue({
    kind: "busy",
    message: "A page is writing a reply with this model. Wait for it to finish, then try again.",
  });
  render(<Library />);
  await user.click(await screen.findByRole("button", { name: "Delete Qwen3.5 2B" }));
  const dialog = await screen.findByRole("alertdialog");
  await user.click(within(dialog).getByRole("button", { name: "Delete model" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(/writing a reply with this model/);
});

test("hf search explains it goes online first", async () => {
  const user = userEvent.setup();
  render(<Library />);
  await screen.findByRole("list", { name: "Models you can download" });
  expect(screen.queryByRole("searchbox", { name: "Search Hugging Face" })).not.toBeInTheDocument();
  expect(screen.getByText(/goes online to huggingface\.co/i)).toHaveTextContent(/network log/i);

  await user.click(screen.getByRole("button", { name: "Continue to search" }));
  const box = screen.getByRole("searchbox", { name: "Search Hugging Face" });
  expect(commands.hfSearch).not.toHaveBeenCalled();
  await user.type(box, "qwen{Enter}");
  expect(commands.hfSearch).toHaveBeenCalledWith("qwen");
});

test("hugging face shows the license before a download and warns when it is unknown", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.hfSearch).mockResolvedValue([
    { repo: "someone/Mystery-GGUF", downloads: 12, likes: 1, license: null, licenseNote: null },
  ]);
  vi.mocked(commands.hfFiles).mockResolvedValue({
    repo: "someone/Mystery-GGUF",
    revision: "9217f5db79a29953eb74d5343926648285ec7e67",
    license: null,
    licenseNote: null,
    files: [
      {
        file: "mystery-Q4_K_M.gguf",
        size: 4 * GB,
        quant: "Q4_K_M",
        sha256: "ab",
        paramsB: null,
        badge: null,
        badgeLabel: "Fit unknown",
        estTokensPerSec: null,
      },
    ],
    notes: [],
  });
  vi.mocked(commands.hfDownload).mockResolvedValue(null);
  render(<Library />);
  await user.click(await screen.findByRole("button", { name: "Continue to search" }));
  await user.type(screen.getByRole("searchbox", { name: "Search Hugging Face" }), "mystery{Enter}");
  await user.click(
    await screen.findByRole("button", { name: "Show files in someone/Mystery-GGUF" }),
  );
  expect(await screen.findByText("Fit unknown")).toBeInTheDocument();
  expect(screen.getAllByText(/does not say what its license allows/i).length).toBeGreaterThan(0);
  await user.click(screen.getByRole("button", { name: "Download mystery-Q4_K_M.gguf" }));
  expect(commands.hfDownload).toHaveBeenCalledWith(
    "someone/Mystery-GGUF",
    "mystery-Q4_K_M.gguf",
    "9217f5db79a29953eb74d5343926648285ec7e67",
  );
});

test("models that see pictures say so", async () => {
  const view = structuredClone(VIEW);
  const first = view.installed[0];
  if (first) {
    first.seesPictures = true;
    first.addonReady = true;
    first.addonBytes = GB / 2;
  }
  const card = view.catalog[0];
  if (card) card.model.seesPictures = true;
  vi.mocked(commands.libraryView).mockResolvedValue(view);
  render(<Library />);
  const installed = await screen.findByRole("list", { name: "Installed models" });
  expect(within(installed).getAllByText("Sees pictures")).toHaveLength(1);
  expect(within(installed).getByText(/3\.1 GB on disk/)).toBeInTheDocument();
  const catalog = screen.getByRole("list", { name: "Models you can download" });
  expect(within(catalog).getAllByText("Sees pictures")).toHaveLength(1);
});
