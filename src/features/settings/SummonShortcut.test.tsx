import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

vi.mock("../../ipc/bindings", () => ({
  commands: {
    summonStatus: vi.fn(),
    setSummonShortcut: vi.fn(),
  },
}));

import { commands } from "../../ipc/bindings";
import { SummonShortcut } from "./SummonShortcut";

beforeEach(() => {
  vi.mocked(commands.summonStatus)
    .mockReset()
    .mockResolvedValue({ shortcut: "Alt+Shift+Space", active: true });
  vi.mocked(commands.setSummonShortcut)
    .mockReset()
    .mockImplementation((shortcut) => Promise.resolve({ shortcut, active: shortcut !== "" }));
});

test("shows the saved shortcut as one key cap per part", async () => {
  render(<SummonShortcut />);
  expect(await screen.findByText("Alt")).toBeInTheDocument();
  expect(screen.getByText("Shift")).toBeInTheDocument();
  expect(screen.getByText("Space")).toBeInTheDocument();
});

test("recording Ctrl+Alt+K saves it in that order", async () => {
  const user = userEvent.setup();
  render(<SummonShortcut />);
  await screen.findByText("Alt");
  await user.click(screen.getByRole("button", { name: "Change" }));
  fireEvent.keyDown(window, { key: "k", code: "KeyK", ctrlKey: true, altKey: true });
  expect(commands.setSummonShortcut).toHaveBeenCalledWith("Ctrl+Alt+K");
});

test("Esc cancels recording and shows the keys again", async () => {
  const user = userEvent.setup();
  render(<SummonShortcut />);
  await screen.findByText("Alt");
  await user.click(screen.getByRole("button", { name: "Change" }));
  expect(screen.getByRole("status")).toHaveTextContent("Press the new shortcut. Esc cancels.");
  fireEvent.keyDown(window, { key: "Escape", code: "Escape" });
  expect(commands.setSummonShortcut).not.toHaveBeenCalled();
  expect(await screen.findByText("Alt")).toBeInTheDocument();
  expect(screen.queryByText("Press the new shortcut. Esc cancels.")).not.toBeInTheDocument();
});

test("a refused shortcut shows the plain reason", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.setSummonShortcut).mockRejectedValue({
    kind: "invalid",
    message: "That shortcut needs Ctrl or Alt, or another app is already using it.",
  });
  render(<SummonShortcut />);
  await screen.findByText("Alt");
  await user.click(screen.getByRole("switch", { name: "Open Nart from anywhere" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "That shortcut needs Ctrl or Alt, or another app is already using it.",
  );
});

test("turning the switch off saves an empty shortcut", async () => {
  const user = userEvent.setup();
  render(<SummonShortcut />);
  await screen.findByText("Alt");
  await user.click(screen.getByRole("switch", { name: "Open Nart from anywhere" }));
  expect(commands.setSummonShortcut).toHaveBeenCalledWith("");
});
