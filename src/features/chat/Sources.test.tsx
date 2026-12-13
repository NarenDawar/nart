import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { commands } from "../../ipc/bindings";
import { Sources } from "./Sources";

vi.mock("../../ipc/bindings", () => ({
  commands: {
    openProjectFile: vi.fn(),
  },
}));

beforeEach(() => {
  vi.mocked(commands.openProjectFile).mockReset().mockResolvedValue(null);
});

test("two excerpts of one file make one entry", () => {
  render(
    <Sources
      sources={[
        { relPath: "notes/chapter-2.md", startLine: 14 },
        { relPath: "notes/chapter-2.md", startLine: 40 },
      ]}
      projectId={1}
    />,
  );

  expect(screen.getAllByRole("listitem")).toHaveLength(1);
});

test("the file name and its folder part show", () => {
  render(<Sources sources={[{ relPath: "notes/chapter-2.md", startLine: 14 }]} projectId={1} />);

  expect(screen.getByText("chapter-2.md")).toBeInTheDocument();
  expect(screen.getByText("notes")).toBeInTheDocument();
});

test("clicking a file asks the app to show it in its folder", async () => {
  const user = userEvent.setup();
  render(<Sources sources={[{ relPath: "notes/chapter-2.md", startLine: 14 }]} projectId={7} />);

  await user.click(screen.getByTitle("Show notes/chapter-2.md in its folder"));

  expect(commands.openProjectFile).toHaveBeenCalledWith(7, "notes/chapter-2.md");
});

test("a refused open shows the plain reason", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.openProjectFile).mockRejectedValue({
    kind: "not_found",
    message: "That file is no longer in the folder.",
  });
  render(<Sources sources={[{ relPath: "notes/chapter-2.md", startLine: 14 }]} projectId={7} />);

  await user.click(screen.getByTitle("Show notes/chapter-2.md in its folder"));

  expect(await screen.findByRole("alert")).toHaveTextContent(
    "That file is no longer in the folder.",
  );
});

test("without a project the files are plain text, not buttons", () => {
  render(<Sources sources={[{ relPath: "notes/chapter-2.md", startLine: 14 }]} projectId={null} />);

  expect(screen.queryByRole("button")).not.toBeInTheDocument();
  expect(screen.getByText("chapter-2.md")).toBeInTheDocument();
  expect(screen.getByText("notes")).toBeInTheDocument();
});

test("an empty list renders nothing", () => {
  const { container } = render(<Sources sources={[]} projectId={1} />);

  expect(container).toBeEmptyDOMElement();
});
