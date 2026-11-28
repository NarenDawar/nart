import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

vi.mock("../../ipc/bindings", () => ({
  commands: { exportAll: vi.fn(), deleteAllData: vi.fn() },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(), save: vi.fn() }));

import { open } from "@tauri-apps/plugin-dialog";
import { commands } from "../../ipc/bindings";
import { DataControls } from "./DataControls";

beforeEach(() => {
  vi.mocked(commands.exportAll).mockReset();
  vi.mocked(commands.deleteAllData).mockReset();
  vi.mocked(open).mockReset();
});

test("delete all data requires confirmation and says it cannot be undone", async () => {
  const user = userEvent.setup();
  const onDeleted = vi.fn();
  vi.mocked(commands.deleteAllData).mockResolvedValue({ notice: null });
  render(<DataControls onDeleted={onDeleted} />);

  // Nothing happens from the first click except asking.
  await user.click(screen.getByRole("button", { name: "Delete all data" }));
  expect(commands.deleteAllData).not.toHaveBeenCalled();
  const dialog = await screen.findByRole("alertdialog", { name: "Delete all data?" });
  expect(within(dialog).getByText(/cannot be undone/i)).toBeInTheDocument();
  expect(within(dialog).getByText(/every page/i)).toBeInTheDocument();

  // The confirm button stays off until the word is typed exactly.
  const confirm = within(dialog).getByRole("button", { name: "Delete everything" });
  expect(confirm).toBeDisabled();
  const box = within(dialog).getByRole("textbox", { name: /Type DELETE/ });
  await user.type(box, "delete");
  expect(confirm).toBeDisabled();
  await user.clear(box);
  await user.type(box, "DELETE");
  expect(confirm).toBeEnabled();

  // Models are kept unless the box is ticked.
  await user.click(confirm);
  expect(commands.deleteAllData).toHaveBeenCalledWith(false);
  await vi.waitFor(() => {
    expect(onDeleted).toHaveBeenCalledWith(null);
  });
});

test("cancelling the confirmation deletes nothing and forgets the typed word", async () => {
  const user = userEvent.setup();
  render(<DataControls onDeleted={() => undefined} />);
  await user.click(screen.getByRole("button", { name: "Delete all data" }));
  await user.type(await screen.findByRole("textbox", { name: /Type DELETE/ }), "DELETE");
  await user.click(screen.getByRole("button", { name: "Keep my data" }));
  expect(commands.deleteAllData).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "Delete all data" }));
  expect(await screen.findByRole("textbox", { name: /Type DELETE/ })).toHaveValue("");
});

test("ticking the models box deletes the downloaded models too", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.deleteAllData).mockResolvedValue({ notice: null });
  render(<DataControls onDeleted={() => undefined} />);
  await user.click(screen.getByRole("button", { name: "Delete all data" }));
  const dialog = await screen.findByRole("alertdialog");
  await user.click(within(dialog).getByRole("checkbox", { name: /downloaded models/i }));
  await user.type(within(dialog).getByRole("textbox", { name: /Type DELETE/ }), "DELETE");
  await user.click(within(dialog).getByRole("button", { name: "Delete everything" }));
  expect(commands.deleteAllData).toHaveBeenCalledWith(true);
});

test("a failed delete says what happened and keeps the dialog open", async () => {
  const user = userEvent.setup();
  const onDeleted = vi.fn();
  vi.mocked(commands.deleteAllData).mockRejectedValue({
    kind: "invalid",
    message: "A reply could not be stopped just yet. Wait a moment, then try again.",
  });
  render(<DataControls onDeleted={onDeleted} />);
  await user.click(screen.getByRole("button", { name: "Delete all data" }));
  const dialog = await screen.findByRole("alertdialog");
  await user.type(within(dialog).getByRole("textbox", { name: /Type DELETE/ }), "DELETE");
  await user.click(within(dialog).getByRole("button", { name: "Delete everything" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(/could not be stopped/);
  expect(onDeleted).not.toHaveBeenCalled();
});

test("export all asks for a folder, then says where the files went", async () => {
  const user = userEvent.setup();
  vi.mocked(open).mockResolvedValue("C:\\Users\\me\\Documents");
  vi.mocked(commands.exportAll).mockResolvedValue({
    folder: "C:\\Users\\me\\Documents\\Moss export",
    count: 3,
  });
  render(<DataControls onDeleted={() => undefined} />);
  // Plain about the files being readable by anyone.
  expect(screen.getByText(/not encrypted/i)).toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "Export all as Markdown" }));
  expect(open).toHaveBeenCalledWith(expect.objectContaining({ directory: true }));
  expect(commands.exportAll).toHaveBeenCalledWith("markdown", "C:\\Users\\me\\Documents");
  expect(await screen.findByRole("status")).toHaveTextContent(/3 pages.*Moss export/);

  await user.click(screen.getByRole("button", { name: "Export all as JSON" }));
  expect(commands.exportAll).toHaveBeenLastCalledWith("json", "C:\\Users\\me\\Documents");
});

test("closing the folder picker exports nothing", async () => {
  const user = userEvent.setup();
  vi.mocked(open).mockResolvedValue(null);
  render(<DataControls onDeleted={() => undefined} />);
  await user.click(screen.getByRole("button", { name: "Export all as JSON" }));
  expect(commands.exportAll).not.toHaveBeenCalled();
});

async function confirmDelete(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByRole("button", { name: "Delete all data" }));
  const dialog = await screen.findByRole("alertdialog");
  await user.type(within(dialog).getByRole("textbox", { name: /Type DELETE/ }), "DELETE");
  await user.click(within(dialog).getByRole("button", { name: "Delete everything" }));
  return dialog;
}

test("a delete that left the models behind still starts over, and passes the notice on", async () => {
  const user = userEvent.setup();
  const onDeleted = vi.fn();
  const notice = "Your pages and the key are deleted. The downloaded models could not be removed.";
  vi.mocked(commands.deleteAllData).mockResolvedValue({ notice });
  render(<DataControls onDeleted={onDeleted} />);
  await confirmDelete(user);
  await vi.waitFor(() => {
    expect(onDeleted).toHaveBeenCalledWith(notice);
  });
  // The dialog is closed: nothing is left to confirm.
  expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
});

test("a delete that stopped part way also starts over, with the plain reason", async () => {
  const user = userEvent.setup();
  const onDeleted = vi.fn();
  const message = "Deleting stopped part way. Close every window of Moss, then open it again.";
  vi.mocked(commands.deleteAllData).mockRejectedValue({ kind: "wiped", message });
  render(<DataControls onDeleted={onDeleted} />);
  await confirmDelete(user);
  await vi.waitFor(() => {
    expect(onDeleted).toHaveBeenCalledWith(message);
  });
});

test("a delete that deleted nothing keeps the dialog and the page as they are", async () => {
  const user = userEvent.setup();
  const onDeleted = vi.fn();
  vi.mocked(commands.deleteAllData).mockRejectedValue({
    kind: "invalid",
    message: "Nothing was deleted. Another program is using the notebook file.",
  });
  render(<DataControls onDeleted={onDeleted} />);
  const dialog = await confirmDelete(user);
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(/Nothing was deleted/);
  expect(onDeleted).not.toHaveBeenCalled();
});

test("the delete copy is true for both choices", () => {
  render(<DataControls onDeleted={() => undefined} />);
  expect(screen.getByText(/empty notebook.*back to setup/s)).toBeInTheDocument();
  expect(screen.queryByText(/as if it were new/)).not.toBeInTheDocument();
});
