import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

vi.mock("../../ipc/bindings", () => ({
  commands: { resetAfterKeyLoss: vi.fn() },
  events: { netActivity: { listen: vi.fn(() => Promise.resolve(() => undefined)) } },
}));

import { commands } from "../../ipc/bindings";
import { KeyMissingScreen } from "./KeyMissingScreen";

beforeEach(() => {
  vi.mocked(commands.resetAfterKeyLoss).mockReset();
});

test("KeyMissingScreen explains and requires typing RESET before wiping", async () => {
  const user = userEvent.setup();
  const onReset = vi.fn();
  vi.mocked(commands.resetAfterKeyLoss).mockResolvedValue(null);
  render(<KeyMissingScreen onReset={onReset} />);

  // Says what happened, what it means, and that models are kept.
  expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent(/unlock/i);
  expect(screen.getByText(/key that unlocks it/i)).toBeInTheDocument();
  expect(screen.getByText(/can.t be read/i)).toBeInTheDocument();
  expect(screen.getByText(/Models you downloaded stay/i)).toBeInTheDocument();

  const button = screen.getByRole("button", { name: "Start fresh" });
  expect(button).toBeDisabled();
  const box = screen.getByRole("textbox", { name: /Type RESET/ });
  await user.type(box, "reset");
  expect(button).toBeDisabled();
  await user.click(button);
  expect(commands.resetAfterKeyLoss).not.toHaveBeenCalled();

  await user.clear(box);
  await user.type(box, "RESET");
  expect(button).toBeEnabled();
  await user.click(button);
  expect(commands.resetAfterKeyLoss).toHaveBeenCalledWith("RESET");
  expect(onReset).toHaveBeenCalled();
});

test("a failed reset says so in plain words and keeps the screen", async () => {
  const user = userEvent.setup();
  const onReset = vi.fn();
  vi.mocked(commands.resetAfterKeyLoss).mockRejectedValue({
    kind: "io",
    message: "A file operation failed: the file is in use",
  });
  render(<KeyMissingScreen onReset={onReset} />);
  await user.type(screen.getByRole("textbox", { name: /Type RESET/ }), "RESET");
  await user.click(screen.getByRole("button", { name: "Start fresh" }));
  const alert = await screen.findByRole("alert");
  // Plain words, never the raw error text.
  expect(alert).toHaveTextContent(/could not be deleted/);
  expect(alert).not.toHaveTextContent(/file operation|in use/);
  expect(onReset).not.toHaveBeenCalled();
});

test("a key that does not match says so and still offers Start fresh", async () => {
  const user = userEvent.setup();
  const onReset = vi.fn();
  vi.mocked(commands.resetAfterKeyLoss).mockResolvedValue(null);
  render(<KeyMissingScreen reason="wrong_key" onReset={onReset} />);
  expect(screen.getByText(/doesn.t match this notebook/i)).toBeInTheDocument();
  expect(screen.getByText(/copied here from another computer/i)).toBeInTheDocument();
  // Not the missing-key story, and no endless "try again".
  expect(screen.queryByText(/that key is gone/i)).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /try again/i })).not.toBeInTheDocument();
  await user.type(screen.getByRole("textbox", { name: /Type RESET/ }), "RESET");
  await user.click(screen.getByRole("button", { name: "Start fresh" }));
  expect(commands.resetAfterKeyLoss).toHaveBeenCalledWith("RESET");
  expect(onReset).toHaveBeenCalled();
});
