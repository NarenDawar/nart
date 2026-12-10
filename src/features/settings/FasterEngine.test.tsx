import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

let send: ((e: { payload: { downloaded: number; total: number } }) => void) | null = null;

vi.mock("../../ipc/bindings", () => ({
  commands: {
    fasterEngineStatus: vi.fn(),
    downloadFasterEngine: vi.fn(),
    cancelFasterEngineDownload: vi.fn(),
    removeFasterEngine: vi.fn(),
    retryFasterEngine: vi.fn(),
  },
  events: {
    engineDownload: {
      listen: vi.fn((cb: typeof send) => {
        send = cb;
        return Promise.resolve(() => undefined);
      }),
    },
  },
}));

import { act } from "react";
import { commands, type FasterEngineView } from "../../ipc/bindings";
import { FasterEngine } from "./FasterEngine";

const base: FasterEngineView = {
  available: true,
  installed: false,
  downloading: false,
  sizeBytes: 708_924_451,
  failed: false,
  running: false,
};

beforeEach(() => {
  vi.mocked(commands.fasterEngineStatus).mockReset();
  vi.mocked(commands.downloadFasterEngine).mockReset();
  vi.mocked(commands.retryFasterEngine).mockReset();
});

test("hidden_without_nvidia", async () => {
  vi.mocked(commands.fasterEngineStatus).mockResolvedValue({ ...base, available: false });
  const { container } = render(<FasterEngine />);
  await act(async () => {
    await Promise.resolve();
  });
  expect(container).toBeEmptyDOMElement();
});

test("download_shows_progress_then_installed", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.fasterEngineStatus).mockResolvedValue(base);
  let finish: (v: FasterEngineView) => void = () => undefined;
  vi.mocked(commands.downloadFasterEngine).mockReturnValue(
    new Promise((r) => {
      finish = r;
    }),
  );
  render(<FasterEngine />);
  expect(await screen.findByText("Faster engine for NVIDIA cards")).toBeInTheDocument();
  expect(screen.getByText("About 677 MB. Only helps NVIDIA graphics cards.")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Download" }));
  act(() => {
    send?.({ payload: { downloaded: 354_462_226, total: 708_924_451 } });
  });
  expect(
    screen.getByRole("progressbar", { name: "Downloading the faster engine" }),
  ).toHaveAttribute("aria-valuenow", "50");
  await act(async () => {
    finish({ ...base, installed: true, running: true });
    await Promise.resolve();
  });
  expect(screen.getByText("Installed and running.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Remove" })).toBeInTheDocument();
});

test("failed_note_and_try_again", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.fasterEngineStatus).mockResolvedValue({
    ...base,
    installed: true,
    failed: true,
  });
  vi.mocked(commands.retryFasterEngine).mockResolvedValue({ ...base, installed: true });
  render(<FasterEngine />);
  expect(
    await screen.findByText(
      "The faster engine did not start on this PC, so Nart is using the standard one.",
    ),
  ).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Try it again" }));
  expect(commands.retryFasterEngine).toHaveBeenCalled();
  expect(screen.queryByText(/did not start on this PC/)).not.toBeInTheDocument();
});
