import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

vi.mock("../../ipc/bindings", () => ({
  commands: { unlock: vi.fn(), resetAfterKeyLoss: vi.fn() },
  events: { netActivity: { listen: vi.fn(() => Promise.resolve(() => undefined)) } },
}));

import { commands } from "../../ipc/bindings";
import { UnlockScreen } from "./UnlockScreen";

beforeEach(() => {
  vi.mocked(commands.unlock).mockReset();
});

test("unlock screen explains, retries, and never shows raw errors", async () => {
  const user = userEvent.setup();
  const onUnlocked = vi.fn();
  render(<UnlockScreen onUnlocked={onUnlocked} />);

  expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent(/open your notebook/i);
  expect(screen.getByText(/locked with a passphrase/i)).toBeInTheDocument();
  const open = screen.getByRole("button", { name: "Open notebook" });
  expect(open).toBeDisabled();

  // A wrong passphrase: the plain sentence, the field emptied, another try allowed.
  vi.mocked(commands.unlock).mockRejectedValueOnce({
    kind: "invalid",
    message: "That passphrase didn't open your notebook. Try again.",
  });
  const box = screen.getByLabelText("Passphrase");
  await user.type(box, "nope");
  await user.click(open);
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "That passphrase didn't open your notebook. Try again.",
  );
  expect(box).toHaveValue("");
  expect(onUnlocked).not.toHaveBeenCalled();

  // Anything else is replaced by one fixed sentence, never the raw cause.
  vi.mocked(commands.unlock).mockRejectedValueOnce({
    kind: "database",
    message: "sqlcipher: file is not a database (code 26)",
  });
  await user.type(box, "again");
  await user.click(screen.getByRole("button", { name: "Open notebook" }));
  const alert = await screen.findByText(/could not be opened just now/i);
  expect(alert).not.toHaveTextContent(/sqlcipher|code 26/i);

  vi.mocked(commands.unlock).mockResolvedValueOnce(null);
  await user.type(box, "right one");
  await user.click(screen.getByRole("button", { name: "Open notebook" }));
  expect(commands.unlock).toHaveBeenLastCalledWith("right one");
  expect(onUnlocked).toHaveBeenCalledTimes(1);
});

test("forgetting the passphrase offers only a typed-confirmation fresh start", async () => {
  const user = userEvent.setup();
  render(<UnlockScreen onUnlocked={vi.fn()} />);
  await user.click(screen.getByRole("button", { name: "I forgot my passphrase" }));
  expect(screen.getByText(/can't be recovered. Not by you, and not by anyone else/i)).toBeVisible();
  expect(screen.getByRole("button", { name: "Start fresh" })).toBeDisabled();
});
