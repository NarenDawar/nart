import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { IndexStatus, Project, SearchModelDownload } from "../../ipc/bindings";

const bus = vi.hoisted(() => ({
  rag: [] as ((e: { payload: IndexStatus }) => void)[],
  download: [] as ((e: { payload: SearchModelDownload }) => void)[],
}));

vi.mock("../../ipc/bindings", () => ({
  commands: {
    setProjectFolder: vi.fn(),
    indexProject: vi.fn(() => Promise.resolve(null)),
    projectIndexStatus: vi.fn(),
    searchModelStatus: vi.fn(),
    downloadSearchModel: vi.fn(() => Promise.resolve(null)),
    cancelSearchModelDownload: vi.fn(() => Promise.resolve()),
    openProjectFile: vi.fn(() => Promise.resolve(null)),
  },
  events: {
    ragProgress: {
      listen: vi.fn((cb: (e: { payload: IndexStatus }) => void) => {
        bus.rag.push(cb);
        return Promise.resolve(() => undefined);
      }),
    },
    ragSearchModelDownload: {
      listen: vi.fn((cb: (e: { payload: SearchModelDownload }) => void) => {
        bus.download.push(cb);
        return Promise.resolve(() => undefined);
      }),
    },
  },
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

import { open } from "@tauri-apps/plugin-dialog";
import { commands } from "../../ipc/bindings";
import { FolderSection } from "./FolderSection";

function emitRag(payload: IndexStatus) {
  for (const h of bus.rag) h({ payload });
}

function emitDownload(payload: SearchModelDownload) {
  for (const h of bus.download) h({ payload });
}

function status(overrides: Partial<IndexStatus> = {}): IndexStatus {
  return {
    projectId: 1,
    running: false,
    filesDone: 0,
    filesTotal: 0,
    indexedFiles: 0,
    skippedFiles: 0,
    leftOut: 0,
    chunks: 0,
    vectors: 0,
    indexedAt: null,
    problem: null,
    ...overrides,
  };
}

function project(overrides: Partial<Project> = {}): Project {
  return {
    id: 1,
    name: "Thesis",
    instructions: "",
    folder: null,
    createdAt: 1,
    pageCount: 0,
    indexedAt: null,
    ...overrides,
  };
}

function setup(p: Project = project()) {
  const user = userEvent.setup();
  const onChanged = vi.fn();
  render(<FolderSection project={p} onChanged={onChanged} />);
  return { user, onChanged };
}

beforeEach(() => {
  bus.rag.length = 0;
  bus.download.length = 0;
  vi.mocked(open).mockReset();
  vi.mocked(commands.projectIndexStatus).mockReset().mockResolvedValue(status());
  vi.mocked(commands.searchModelStatus)
    .mockReset()
    .mockResolvedValue({ installed: true, sizeBytes: 0, downloading: false });
  vi.mocked(commands.indexProject).mockReset().mockResolvedValue(null);
  vi.mocked(commands.setProjectFolder).mockReset();
  vi.mocked(commands.downloadSearchModel).mockReset().mockResolvedValue(null);
  vi.mocked(commands.cancelSearchModelDownload).mockReset().mockResolvedValue(undefined);
});

test("choosing a folder calls setProjectFolder with the picked path", async () => {
  vi.mocked(open).mockResolvedValue("C:\\Users\\me\\Documents\\Thesis");
  const changed = project({ folder: "C:\\Users\\me\\Documents\\Thesis" });
  vi.mocked(commands.setProjectFolder).mockResolvedValue(changed);
  const { user, onChanged } = setup();

  await user.click(screen.getByRole("button", { name: /Choose folder/ }));

  expect(open).toHaveBeenCalledWith({
    directory: true,
    title: "Choose the project's folder",
  });
  await waitFor(() => {
    expect(commands.setProjectFolder).toHaveBeenCalledWith(1, "C:\\Users\\me\\Documents\\Thesis");
  });
  expect(onChanged).toHaveBeenCalledWith(changed);
});

test("cancelling the picker changes nothing", async () => {
  vi.mocked(open).mockResolvedValue(null);
  const { user } = setup();

  await user.click(screen.getByRole("button", { name: /Choose folder/ }));

  await waitFor(() => {
    expect(open).toHaveBeenCalled();
  });
  await act(() => Promise.resolve());
  expect(commands.setProjectFolder).not.toHaveBeenCalled();
});

test("a finished index says how many files are ready", async () => {
  vi.mocked(commands.projectIndexStatus).mockResolvedValue(
    status({ indexedFiles: 12, skippedFiles: 1, indexedAt: 100 }),
  );
  setup(project({ folder: "C:/docs/thesis" }));

  expect(
    await screen.findByText("12 files ready to search, 1 skipped (not text or too large)."),
  ).toBeInTheDocument();
});

test("progress for this project shows, and for another project is ignored", async () => {
  vi.mocked(commands.projectIndexStatus).mockResolvedValue(
    status({ running: true, filesDone: 0, filesTotal: 12 }),
  );
  setup(project({ folder: "C:/docs/thesis" }));
  await screen.findByText("Reading files: 0 of 12");

  act(() => {
    emitRag(status({ projectId: 2, running: true, filesDone: 9, filesTotal: 12 }));
  });
  expect(screen.queryByText("Reading files: 9 of 12")).not.toBeInTheDocument();

  act(() => {
    emitRag(status({ projectId: 1, running: true, filesDone: 3, filesTotal: 12 }));
  });
  expect(await screen.findByText("Reading files: 3 of 12")).toBeInTheDocument();
});

test("Check for changes indexes the project", async () => {
  const { user } = setup(project({ folder: "C:/docs/thesis" }));

  await user.click(screen.getByRole("button", { name: "Check for changes" }));

  expect(commands.indexProject).toHaveBeenCalledWith(1);
});

test("Remove folder clears the folder", async () => {
  vi.mocked(commands.setProjectFolder).mockResolvedValue(project({ folder: null }));
  const { user } = setup(project({ folder: "C:/docs/thesis" }));

  await user.click(screen.getByRole("button", { name: "Remove folder" }));

  await waitFor(() => {
    expect(commands.setProjectFolder).toHaveBeenCalledWith(1, null);
  });
});

test("an uninstalled search model shows its size and downloads on click", async () => {
  vi.mocked(commands.searchModelStatus).mockResolvedValue({
    installed: false,
    sizeBytes: 639_150_592,
    downloading: false,
  });
  const { user } = setup(project({ folder: "C:/docs/thesis" }));

  expect(await screen.findByText(/640 MB/)).toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "Download search model" }));

  expect(commands.downloadSearchModel).toHaveBeenCalled();
});

test("a running search model download shows its percentage", async () => {
  vi.mocked(commands.searchModelStatus).mockResolvedValue({
    installed: false,
    sizeBytes: 639_150_592,
    downloading: false,
  });
  setup(project({ folder: "C:/docs/thesis" }));
  await screen.findByRole("button", { name: "Download search model" });

  act(() => {
    emitDownload({
      downloaded: 5_000_000,
      total: 10_000_000,
      bytesPerSec: 1_000_000,
      state: "running",
      message: null,
    });
  });

  expect(await screen.findByText("Downloading the search model: 50%")).toBeInTheDocument();
});
