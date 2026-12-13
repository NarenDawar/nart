import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ConversationSummary, Project } from "../../ipc/bindings";
import { ProjectView } from "./ProjectView";

vi.mock("../../ipc/bindings", () => ({
  commands: {
    projectIndexStatus: vi.fn(() =>
      Promise.resolve({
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
      }),
    ),
    searchModelStatus: vi.fn(() =>
      Promise.resolve({ installed: true, sizeBytes: 0, downloading: false }),
    ),
    indexProject: vi.fn(() => Promise.resolve(null)),
    setProjectFolder: vi.fn(),
    downloadSearchModel: vi.fn(() => Promise.resolve(null)),
    cancelSearchModelDownload: vi.fn(() => Promise.resolve()),
    openProjectFile: vi.fn(() => Promise.resolve(null)),
  },
  events: {
    ragProgress: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
    ragSearchModelDownload: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
  },
}));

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

function page(id: number, title: string): ConversationSummary {
  return {
    id,
    title,
    createdAt: 1,
    updatedAt: 1,
    modelId: null,
    activeLeafId: null,
    pinned: false,
    projectId: 1,
  };
}

function setup(overrides: Partial<Parameters<typeof ProjectView>[0]> = {}) {
  const user = userEvent.setup();
  const props: Parameters<typeof ProjectView>[0] = {
    project: project(),
    pages: [],
    onNewPage: vi.fn(),
    onOpenPage: vi.fn(),
    onRename: vi.fn(() => Promise.resolve()),
    onSetInstructions: vi.fn((text: string) => Promise.resolve(project({ instructions: text }))),
    onFolderChanged: vi.fn(),
    onDelete: vi.fn(() => Promise.resolve()),
    ...overrides,
  };
  render(<ProjectView {...props} />);
  return { user, props };
}

test("renaming on Enter calls onRename with the new name", async () => {
  const { user, props } = setup();
  const input = screen.getByRole("textbox", { name: "Project name" });

  await user.clear(input);
  await user.type(input, "New thesis{Enter}");

  expect(props.onRename).toHaveBeenCalledWith("New thesis");
});

test("an empty name is not saved", async () => {
  const { user, props } = setup();
  const input = screen.getByRole("textbox", { name: "Project name" });

  await user.clear(input);
  await user.type(input, "{Enter}");

  expect(props.onRename).not.toHaveBeenCalled();
});

test("instructions save only after a change, then say they were saved", async () => {
  const { user, props } = setup();
  const save = screen.getByRole("button", { name: "Save" });
  expect(save).toBeDisabled();

  await user.type(
    screen.getByRole("textbox", { name: "Instructions for this project" }),
    "Use British spelling.",
  );
  expect(save).toBeEnabled();

  await user.click(save);

  expect(props.onSetInstructions).toHaveBeenCalledWith("Use British spelling.");
  expect(await screen.findByText("Saved.")).toBeInTheDocument();
});

test("a refused save shows the plain reason", async () => {
  const onSetInstructions = vi.fn(() =>
    // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- commands reject with the AppError shape
    Promise.reject({ kind: "invalid", message: "That project is no longer there." }),
  );
  const { user } = setup({ onSetInstructions });

  await user.type(screen.getByRole("textbox", { name: "Instructions for this project" }), "More");
  await user.click(screen.getByRole("button", { name: "Save" }));

  expect(await screen.findByRole("alert")).toHaveTextContent("That project is no longer there.");
});

test("New page in this project calls onNewPage", async () => {
  const { user, props } = setup();

  await user.click(screen.getByRole("button", { name: "New page in this project" }));

  expect(props.onNewPage).toHaveBeenCalled();
});

test("the project's pages open on click", async () => {
  const { user, props } = setup({ pages: [page(4, "First chapter"), page(5, "Second chapter")] });

  await user.click(screen.getByRole("button", { name: "Second chapter" }));

  expect(props.onOpenPage).toHaveBeenCalledWith(5);
});

test("delete says the pages are kept and deletes the project", async () => {
  const { user, props } = setup({ project: project({ pageCount: 2 }) });

  await user.click(screen.getByRole("button", { name: "Delete project" }));
  const dialog = await screen.findByRole("alertdialog");

  expect(
    within(dialog).getByText(/Its pages are kept and move out of the project\./),
  ).toBeInTheDocument();

  await user.click(within(dialog).getByRole("button", { name: "Delete project" }));

  await vi.waitFor(() => {
    expect(props.onDelete).toHaveBeenCalled();
  });
});
