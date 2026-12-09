import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { RemoteView } from "../../ipc/bindings";

vi.mock("../../ipc/bindings", () => ({
  commands: {
    remoteStatus: vi.fn(),
    checkRemoteCode: vi.fn(),
    connectRemote: vi.fn(),
    forgetRemote: vi.fn(),
  },
}));

import { commands } from "../../ipc/bindings";
import { LAN_WARNING, RemoteSettings } from "./RemoteSettings";

const VIEW: RemoteView = {
  id: 1,
  label: "quiet-river-42.trycloudflare.com",
  model: "qwen2.5-32b-instruct-q4_k_m.gguf",
  context: 16384,
  lanHttpWarning: false,
  reachable: true,
};

const BAD =
  "That isn't a Nart connection code. Copy the whole line the notebook printed, including the nart1 part at the start.";

beforeEach(() => {
  vi.mocked(commands.remoteStatus).mockReset().mockResolvedValue(null);
  vi.mocked(commands.checkRemoteCode)
    .mockReset()
    .mockResolvedValue({ label: VIEW.label, lanHttp: false });
  vi.mocked(commands.connectRemote).mockReset();
  vi.mocked(commands.forgetRemote).mockReset();
});

test("explains what remote use means, in three plain points", async () => {
  render(<RemoteSettings />);
  expect(
    screen.getByRole("heading", { name: "Use a bigger model on another computer" }),
  ).toBeInTheDocument();
  expect(screen.getByText("Replies are made on that computer, not this one.")).toBeInTheDocument();
  expect(
    screen.getByText(
      /tunnel provider and the host .* \(for Kaggle, Google\) can technically see them/,
    ),
  ).toBeInTheDocument();
  expect(
    screen.getByText("Your pages stay stored, encrypted, on this computer."),
  ).toBeInTheDocument();
  expect(screen.getByText("remote/kaggle/README.md")).toBeInTheDocument();
  expect(screen.getAllByRole("listitem")).toHaveLength(6);
  expect(await screen.findByLabelText("Connection code")).toBeInTheDocument();
});

test("pasting a bad code shows the reason and saves nothing", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.checkRemoteCode).mockRejectedValue({ kind: "invalid", message: BAD });
  render(<RemoteSettings />);
  const box = await screen.findByLabelText("Connection code");
  await user.type(box, "hello there");
  await user.click(screen.getByRole("button", { name: "Connect" }));
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent(BAD);
  expect(alert).toHaveTextContent("Nothing was saved.");
  expect(commands.checkRemoteCode).toHaveBeenCalledWith("hello there");
  expect(commands.connectRemote).not.toHaveBeenCalled();
  // Still nothing saved: the paste box stays, no engine is shown.
  expect(screen.getByLabelText("Connection code")).toHaveAttribute("aria-invalid", "true");
  expect(screen.queryByText("Forget this engine")).not.toBeInTheDocument();
  expect(screen.queryByText(VIEW.label)).not.toBeInTheDocument();
  // An empty paste never reaches the app.
  await user.clear(box);
  await user.click(screen.getByRole("button", { name: "Connect" }));
  expect(commands.checkRemoteCode).toHaveBeenCalledTimes(1);
});

test("lan http shows the warning before anything is sent, and Cancel sends nothing", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.checkRemoteCode).mockResolvedValue({ label: "192.168.1.20", lanHttp: true });
  vi.mocked(commands.connectRemote).mockResolvedValue({
    ...VIEW,
    label: "192.168.1.20",
    lanHttpWarning: true,
  });
  render(<RemoteSettings />);
  const box = await screen.findByLabelText("Connection code");
  await user.type(box, "nart1:abc");
  await user.click(screen.getByRole("button", { name: "Connect" }));
  // Asked first: the warning is up and nothing has been sent.
  let dialog = await screen.findByRole("alertdialog", { name: "Connect over plain http?" });
  expect(within(dialog).getByText(LAN_WARNING)).toBeVisible();
  expect(commands.connectRemote).not.toHaveBeenCalled();
  expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
  await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(commands.connectRemote).not.toHaveBeenCalled();
  expect(screen.queryByText("Forget this engine")).not.toBeInTheDocument();
  await waitFor(() => {
    expect(box).toHaveFocus();
  });
  // Saying yes connects, and the connected view keeps the warning.
  await user.click(screen.getByRole("button", { name: "Connect" }));
  dialog = await screen.findByRole("alertdialog");
  await user.click(within(dialog).getByRole("button", { name: "Connect anyway" }));
  expect(commands.connectRemote).toHaveBeenCalledWith("nart1:abc", true);
  expect(await screen.findByText(LAN_WARNING)).toBeVisible();
  expect(screen.getByText("192.168.1.20")).toBeInTheDocument();
});

test("an https code connects without asking and never allows plain http", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.connectRemote).mockResolvedValue(VIEW);
  render(<RemoteSettings />);
  await user.type(await screen.findByLabelText("Connection code"), "nart1:abc");
  await user.click(screen.getByRole("button", { name: "Connect" }));
  expect(await screen.findByText(VIEW.model)).toBeInTheDocument();
  expect(commands.connectRemote).toHaveBeenCalledWith("nart1:abc", false);
  expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
});

test("an https engine has no warning and shows its model and memory", async () => {
  vi.mocked(commands.remoteStatus).mockResolvedValue(VIEW);
  render(<RemoteSettings />);
  expect(await screen.findByText(VIEW.model)).toBeInTheDocument();
  expect(screen.getByText("16,384 tokens")).toBeInTheDocument();
  expect(screen.getByText("Answered the last time it was asked")).toBeInTheDocument();
  expect(screen.queryByText(LAN_WARNING)).not.toBeInTheDocument();
});

test("forget asks first, and keeping it changes nothing", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.remoteStatus).mockResolvedValue(VIEW);
  vi.mocked(commands.forgetRemote).mockResolvedValue(null);
  render(<RemoteSettings />);
  const trigger = await screen.findByRole("button", { name: "Forget this engine" });
  await user.click(trigger);
  let dialog = await screen.findByRole("alertdialog", { name: "Forget your remote engine?" });
  // Focus is inside the dialog, on the safe choice.
  expect(within(dialog).getByRole("button", { name: "Keep it" })).toHaveFocus();
  await user.click(within(dialog).getByRole("button", { name: "Keep it" }));
  expect(commands.forgetRemote).not.toHaveBeenCalled();
  await waitFor(() => {
    expect(trigger).toHaveFocus();
  });
  await user.click(trigger);
  dialog = await screen.findByRole("alertdialog");
  await user.click(within(dialog).getByRole("button", { name: "Forget engine" }));
  expect(commands.forgetRemote).toHaveBeenCalledTimes(1);
  expect(await screen.findByLabelText("Connection code")).toBeInTheDocument();
  expect(screen.queryByText(VIEW.model)).not.toBeInTheDocument();
});

test("a new code replaces the saved engine only after confirming", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.remoteStatus).mockResolvedValue(VIEW);
  vi.mocked(commands.connectRemote).mockResolvedValue({ ...VIEW, model: "llama-3.3-70b.gguf" });
  render(<RemoteSettings />);
  await user.click(await screen.findByRole("button", { name: "Use a new code" }));
  await user.type(screen.getByLabelText("Connection code"), "nart1:new");
  await user.click(screen.getByRole("button", { name: "Connect" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Replace your remote engine?" });
  expect(commands.connectRemote).not.toHaveBeenCalled();
  await user.click(within(dialog).getByRole("button", { name: "Replace it" }));
  expect(commands.connectRemote).toHaveBeenCalledWith("nart1:new", false);
  expect(await screen.findByText("llama-3.3-70b.gguf")).toBeInTheDocument();
});
