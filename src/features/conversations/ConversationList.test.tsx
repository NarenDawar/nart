import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ComponentProps } from "react";

vi.mock("../../ipc/bindings", () => ({ commands: {} }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: vi.fn() }));

import type { ConversationSummary, Project } from "../../ipc/bindings";
import { ConversationList } from "./ConversationList";

function summary(overrides: Partial<ConversationSummary> = {}): ConversationSummary {
  return {
    id: 7,
    title: "Tides",
    createdAt: Date.now(),
    updatedAt: Date.now(),
    modelId: null,
    activeLeafId: null,
    pinned: false,
    projectId: null,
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

function renderList(overrides: Partial<ComponentProps<typeof ConversationList>> = {}) {
  const user = userEvent.setup();
  const props: ComponentProps<typeof ConversationList> = {
    items: [summary()],
    projects: [],
    loading: false,
    error: null,
    search: "",
    onSearch: () => undefined,
    selectedId: null,
    selectedProjectId: null,
    onSelect: () => undefined,
    onOpenProject: () => undefined,
    onPrint: () => undefined,
    onRename: vi.fn(() => Promise.resolve()),
    onCreateProject: vi.fn(() => Promise.resolve(project())),
    onMove: vi.fn(() => Promise.resolve()),
    onDelete: vi.fn(() => Promise.resolve()),
    ...overrides,
  };
  render(<ConversationList {...props} />);
  return { user, props };
}

test("choosing Print or save as PDF from a page's menu calls onPrint with its id", async () => {
  const onPrint = vi.fn();
  const { user } = renderList({ onPrint });

  await user.click(screen.getByRole("button", { name: "More for Tides" }));
  await user.click(await screen.findByRole("menuitem", { name: "Print or save as PDF" }));

  expect(onPrint).toHaveBeenCalledWith(7);
});

test("a project's pages show under it, not in the date groups", async () => {
  const { user } = renderList({
    items: [summary({ projectId: 1 })],
    projects: [project()],
  });

  expect(screen.queryByRole("button", { name: "Tides" })).not.toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "Show pages in Thesis" }));

  expect(screen.getByRole("button", { name: "Tides" })).toBeInTheDocument();
});

test("typing a new project name and pressing Enter creates and opens it", async () => {
  const created = project({ id: 9, name: "Reading" });
  const onCreateProject = vi.fn(() => Promise.resolve(created));
  const onOpenProject = vi.fn();
  const { user } = renderList({ projects: [], onCreateProject, onOpenProject });

  await user.click(screen.getByRole("button", { name: "New project" }));
  await user.type(screen.getByRole("textbox", { name: "Project name" }), "Reading{Enter}");

  expect(onCreateProject).toHaveBeenCalledWith("Reading");
  await vi.waitFor(() => {
    expect(onOpenProject).toHaveBeenCalledWith(9);
  });
});

test("searching hides the Projects section and shows matching project pages", () => {
  renderList({
    items: [summary({ projectId: 1 })],
    projects: [project()],
    search: "tides",
  });

  expect(screen.queryByRole("region", { name: "Projects" })).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Tides" })).toBeInTheDocument();
});

test("Move to project lists the projects and moves the page into one", async () => {
  const onMove = vi.fn(() => Promise.resolve());
  const { user } = renderList({ projects: [project()], onMove });

  await user.click(screen.getByRole("button", { name: "More for Tides" }));
  const trigger = await screen.findByRole("menuitem", { name: "Move to project" });
  trigger.focus();
  await user.keyboard("{ArrowRight}");
  await user.click(await screen.findByRole("menuitem", { name: "Thesis" }));

  expect(onMove).toHaveBeenCalledWith(7, 1);
});

test("Remove from project takes the page out", async () => {
  const onMove = vi.fn(() => Promise.resolve());
  const { user } = renderList({
    items: [summary({ projectId: 1 })],
    projects: [project()],
    onMove,
  });

  await user.click(screen.getByRole("button", { name: "Show pages in Thesis" }));
  await user.click(screen.getByRole("button", { name: "More for Tides" }));
  const trigger = await screen.findByRole("menuitem", { name: "Move to project" });
  trigger.focus();
  await user.keyboard("{ArrowRight}");
  await user.click(await screen.findByRole("menuitem", { name: "Remove from project" }));

  expect(onMove).toHaveBeenCalledWith(7, null);
});

test("the project holding the open page starts open and can still be closed", async () => {
  const { user } = renderList({
    items: [summary({ projectId: 1 })],
    projects: [project()],
    selectedId: 7,
  });

  expect(screen.getByRole("button", { name: "Tides" })).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Hide pages in Thesis" }));
  expect(screen.queryByRole("button", { name: "Tides" })).not.toBeInTheDocument();
});
