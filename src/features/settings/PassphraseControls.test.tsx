import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

vi.mock("../../ipc/bindings", () => ({
  commands: { keyMode: vi.fn(), setPassphrase: vi.fn(), removePassphrase: vi.fn() },
}));

import { commands } from "../../ipc/bindings";
import { PassphraseControls } from "./PassphraseControls";

beforeEach(() => {
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.keyMode).mockResolvedValue({ passphrase: false });
});

test("setting a passphrase warns it cannot be recovered and needs it twice", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.setPassphrase).mockResolvedValue(null);
  render(<PassphraseControls />);

  // The warning is on screen before anything is typed.
  expect(
    await screen.findByText(/can't be recovered. Not by you, and not by anyone else/i),
  ).toBeVisible();
  await user.click(screen.getByRole("button", { name: "Set a passphrase" }));

  const lock = screen.getByRole("button", { name: "Lock with this passphrase" });
  expect(lock).toBeDisabled();
  await user.type(screen.getByLabelText("New passphrase"), "correct horse battery");
  expect(lock).toBeDisabled();
  await user.type(screen.getByLabelText("Type it again"), "correct horse battery");
  expect(lock).toBeEnabled();
  await user.click(lock);

  expect(commands.setPassphrase).toHaveBeenCalledWith(
    "correct horse battery",
    "correct horse battery",
  );
  expect(await screen.findByRole("status")).toHaveTextContent(/ask for this passphrase/i);
  expect(screen.getByRole("button", { name: "Remove the passphrase" })).toBeInTheDocument();
});

test("a refused passphrase shows its plain reason and keeps the form", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.setPassphrase).mockRejectedValue({
    kind: "invalid",
    message: "The two passphrases are different. Type the same one twice.",
  });
  render(<PassphraseControls />);
  await user.click(await screen.findByRole("button", { name: "Set a passphrase" }));
  await user.type(screen.getByLabelText("New passphrase"), "correct horse battery");
  await user.type(screen.getByLabelText("Type it again"), "correct horse batter");
  await user.click(screen.getByRole("button", { name: "Lock with this passphrase" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(/different/);
  expect(screen.getByLabelText("New passphrase")).toBeInTheDocument();
});

test("removing a passphrase asks for the current one", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.keyMode).mockResolvedValue({ passphrase: true });
  vi.mocked(commands.removePassphrase).mockResolvedValue(null);
  render(<PassphraseControls />);
  await user.click(await screen.findByRole("button", { name: "Remove the passphrase" }));
  await user.type(screen.getByLabelText("Current passphrase"), "correct horse battery");
  await user.click(screen.getByRole("button", { name: "Remove it" }));
  expect(commands.removePassphrase).toHaveBeenCalledWith("correct horse battery");
  expect(await screen.findByRole("button", { name: "Set a passphrase" })).toBeInTheDocument();
});
