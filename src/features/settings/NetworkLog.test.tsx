import { render, screen, within } from "@testing-library/react";
import type { NetLogEntry } from "../../ipc/bindings";

vi.mock("../../ipc/bindings", () => ({
  commands: { networkLog: vi.fn() },
  events: {
    netActivity: { listen: vi.fn(() => Promise.resolve(() => undefined)) },
  },
}));

import { commands } from "../../ipc/bindings";
import { NetworkLog } from "./NetworkLog";

const NOW = new Date(2026, 10, 28, 18, 0);

function entry(over: Partial<NetLogEntry>): NetLogEntry {
  return {
    at: new Date(2026, 10, 28, 14, 41).getTime(),
    host: "huggingface.co",
    purpose: "Downloading a model",
    method: "GET",
    bytesIn: 1000,
    bytesOut: 0,
    status: 200,
    ...over,
  };
}

beforeEach(() => {
  vi.mocked(commands.networkLog).mockReset();
});

test("network log lists entries with host, purpose and time", async () => {
  vi.mocked(commands.networkLog).mockResolvedValue([
    entry({}),
    entry({
      at: new Date(2026, 10, 27, 9, 5).getTime(),
      host: "github.com",
      purpose: "Checking for an update",
    }),
  ]);
  render(<NetworkLog now={NOW} />);

  const table = await screen.findByRole("table", { name: "Requests this app has made" });
  const rows = within(table).getAllByRole("row");
  // Header row, then newest first.
  expect(rows).toHaveLength(3);
  const first = within(rows[1] as HTMLElement);
  expect(first.getByText("huggingface.co")).toBeInTheDocument();
  expect(first.getByText("Downloading a model")).toBeInTheDocument();
  const when = first.getByText(/Today/);
  expect(when.tagName).toBe("TIME");
  expect(when).toHaveTextContent(/2:41/);
  expect(when).toHaveAttribute("datetime", new Date(2026, 10, 28, 14, 41).toISOString());

  const second = within(rows[2] as HTMLElement);
  expect(second.getByText("github.com")).toBeInTheDocument();
  expect(second.getByText("Checking for an update")).toBeInTheDocument();
  expect(second.getByText(/Yesterday/)).toBeInTheDocument();
  expect(screen.queryByText(/has left this computer/)).not.toBeInTheDocument();
});

test("says that programs under Connections are not in the log, empty or not", async () => {
  const note =
    "Programs you add under Connections make their own requests, and those are not listed here.";
  vi.mocked(commands.networkLog).mockResolvedValueOnce([]);
  const { unmount } = render(<NetworkLog now={NOW} />);
  expect(await screen.findByText(note, { exact: false })).toBeInTheDocument();
  unmount();
  vi.mocked(commands.networkLog).mockResolvedValueOnce([entry({})]);
  render(<NetworkLog now={NOW} />);
  await screen.findByRole("table");
  expect(screen.getByText(note, { exact: false })).toBeInTheDocument();
});

test("empty network log says nothing has left this computer", async () => {
  vi.mocked(commands.networkLog).mockResolvedValue([]);
  render(<NetworkLog now={NOW} />);
  expect(await screen.findByText("Nothing has left this computer.")).toBeInTheDocument();
  expect(screen.queryByRole("table")).not.toBeInTheDocument();
});

test("a request without an answer says it may have been sent, and a failed load says what to do", async () => {
  vi.mocked(commands.networkLog).mockResolvedValueOnce([entry({ status: 0 })]);
  const { unmount } = render(<NetworkLog now={NOW} />);
  expect(await screen.findByText("No answer. It may still have been sent.")).toBeInTheDocument();
  unmount();

  vi.mocked(commands.networkLog).mockRejectedValueOnce({
    kind: "database",
    message:
      "Your notebook could not be read or saved just now. Try again in a moment. If it keeps happening, close the app and open it again.",
  });
  render(<NetworkLog now={NOW} />);
  expect(await screen.findByRole("alert")).toHaveTextContent(/could not be read or saved/);
});
