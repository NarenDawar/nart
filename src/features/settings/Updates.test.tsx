import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { UpdateView } from "../../ipc/bindings";

// A fake event bus in place of Tauri's `update://progress`.
const bus = vi.hoisted(() => ({
  send: null as null | ((e: { payload: unknown }) => void),
}));

vi.mock("../../ipc/bindings", () => ({
  commands: {
    availableUpdate: vi.fn(),
    checkForUpdate: vi.fn(),
    installUpdate: vi.fn(),
  },
  events: {
    updateProgress: {
      listen: vi.fn((cb: (e: { payload: unknown }) => void) => {
        bus.send = cb;
        return Promise.resolve(() => undefined);
      }),
    },
  },
}));

import { commands } from "../../ipc/bindings";
import { Updates } from "./Updates";
import { useUpdate } from "./useUpdate";

const UPDATE: UpdateView = {
  version: "0.2.0",
  notes: "Faster first run on older laptops.",
  date: "2026-12-20T10:00:00Z",
};

function Harness(p: { on: boolean; onChange: (on: boolean) => void }) {
  const update = useUpdate();
  return <Updates update={update} autoCheck={p.on} onAutoCheck={p.onChange} />;
}

function emitProgress(downloaded: number, total: number | null) {
  act(() => {
    bus.send?.({ payload: { downloaded, total } });
  });
}

beforeEach(() => {
  bus.send = null;
  vi.mocked(commands.availableUpdate).mockReset();
  vi.mocked(commands.checkForUpdate).mockReset();
  vi.mocked(commands.installUpdate).mockReset();
  vi.mocked(commands.availableUpdate).mockResolvedValue(null);
});

test("switch_reflects_and_sets_the_setting", async () => {
  const user = userEvent.setup();
  const onChange = vi.fn();
  render(<Harness on onChange={onChange} />);

  const sw = screen.getByRole("switch", { name: "Check for updates automatically" });
  expect(sw).toBeChecked();

  await user.click(sw);
  expect(onChange).toHaveBeenCalledWith(false);
});

test("check_now_shows_checking_then_none", async () => {
  const user = userEvent.setup();
  let resolveCheck: (value: UpdateView | null) => void = () => undefined;
  const deferred = new Promise<UpdateView | null>((resolve) => {
    resolveCheck = resolve;
  });
  vi.mocked(commands.checkForUpdate).mockReturnValue(deferred);
  render(<Harness on={false} onChange={() => undefined} />);

  await user.click(screen.getByRole("button", { name: "Check now" }));
  const checking = screen.getByRole("button", { name: "Checking..." });
  expect(checking).toBeDisabled();

  await act(async () => {
    resolveCheck(null);
    await Promise.resolve();
  });
  expect(await screen.findByText("You have the newest version.")).toBeInTheDocument();
});

test("check_now_shows_the_update_card", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.checkForUpdate).mockResolvedValue(UPDATE);
  render(<Harness on={false} onChange={() => undefined} />);

  await user.click(screen.getByRole("button", { name: "Check now" }));

  expect(
    await screen.findByRole("heading", { name: "Nart 0.2.0 is ready to install" }),
  ).toBeInTheDocument();
  expect(screen.getByText(/Faster first run on older laptops/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Install and restart" })).toBeInTheDocument();
});

test("long_notes_are_cut_at_600", async () => {
  const user = userEvent.setup();
  const notes = "a".repeat(700);
  vi.mocked(commands.checkForUpdate).mockResolvedValue({ ...UPDATE, notes });
  render(<Harness on={false} onChange={() => undefined} />);

  await user.click(screen.getByRole("button", { name: "Check now" }));

  expect(await screen.findByText(`${"a".repeat(600)}...`)).toBeInTheDocument();
});

test("check_failure_shows_the_message", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.checkForUpdate).mockRejectedValue({
    kind: "network",
    message: "Nart could not check for updates right now. Try again later.",
  });
  render(<Harness on={false} onChange={() => undefined} />);

  await user.click(screen.getByRole("button", { name: "Check now" }));

  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Nart could not check for updates right now. Try again later.",
  );
});

test("install_shows_progress", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.availableUpdate).mockResolvedValue(UPDATE);
  vi.mocked(commands.installUpdate).mockReturnValue(new Promise<null>(() => undefined));
  render(<Harness on={false} onChange={() => undefined} />);

  await user.click(await screen.findByRole("button", { name: "Install and restart" }));

  expect(
    await screen.findByRole("progressbar", { name: "Downloading the update" }),
  ).toBeInTheDocument();

  emitProgress(13_200_000, 26_400_000);

  expect(await screen.findByText("Downloading the update, 13 of 26 MB")).toBeInTheDocument();
  expect(screen.getByRole("progressbar", { name: "Downloading the update" })).toHaveAttribute(
    "aria-valuenow",
    "50",
  );
});

test("install_refusal_shows_the_message", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.availableUpdate).mockResolvedValue(UPDATE);
  vi.mocked(commands.installUpdate).mockRejectedValue({
    kind: "invalid",
    message: "Wait for the reply to finish, then install.",
  });
  render(<Harness on={false} onChange={() => undefined} />);

  await user.click(await screen.findByRole("button", { name: "Install and restart" }));

  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Wait for the reply to finish, then install.",
  );
  expect(screen.getByRole("button", { name: "Install and restart" })).toBeInTheDocument();
});
