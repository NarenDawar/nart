import { act, render, screen } from "@testing-library/react";
import type { NetActivityEvent } from "../ipc/bindings";

// A fake event bus in place of Tauri's `net://activity`.
const bus = vi.hoisted(() => ({
  send: null as null | ((e: { payload: unknown }) => void),
  // What `net_activity_now` answers when the bar opens.
  now: 0,
}));

vi.mock("../ipc/bindings", () => ({
  commands: { netActivityNow: vi.fn(() => Promise.resolve(bus.now)) },
  events: {
    netActivity: {
      listen: vi.fn((cb: (e: { payload: unknown }) => void) => {
        bus.send = cb;
        return Promise.resolve(() => undefined);
      }),
    },
  },
}));

import { events } from "../ipc/bindings";
import { StatusBar } from "./StatusBar";

function emit(p: NetActivityEvent) {
  act(() => {
    bus.send?.({ payload: p });
  });
}

beforeEach(() => {
  bus.now = 0;
});

test("status bar says on this computer only when nothing is in flight", async () => {
  render(<StatusBar />);
  expect(await screen.findByText("On this computer only")).toBeInTheDocument();
  expect(screen.queryByText("Using the internet")).not.toBeInTheDocument();
});

test("status bar shows activity while a request is in flight", async () => {
  render(<StatusBar />);
  await screen.findByText("On this computer only");

  emit({ active: 1, host: "huggingface.co", purpose: "Downloading a model" });
  expect(screen.getByText("Using the internet")).toBeInTheDocument();
  expect(screen.queryByText("On this computer only")).not.toBeInTheDocument();
  // Screen readers also hear what for, and where.
  expect(screen.getByRole("status")).toHaveTextContent(/Downloading a model.*huggingface\.co/);

  // One of two requests ending does not clear it.
  emit({ active: 2, host: "cdn.example.com", purpose: "Downloading a model" });
  emit({ active: 1, host: "cdn.example.com", purpose: null });
  expect(screen.getByText("Using the internet")).toBeInTheDocument();

  // Back to idle only when the count reaches zero.
  emit({ active: 0, host: "huggingface.co", purpose: null });
  expect(screen.getByText("On this computer only")).toBeInTheDocument();
  expect(screen.getByRole("status")).not.toHaveTextContent(/huggingface/);
});

test("status bar announces changes politely", () => {
  render(<StatusBar />);
  expect(screen.getByRole("status")).toHaveAttribute("aria-live", "polite");
});

test("status bar stops listening when it goes away", async () => {
  const unlisten = vi.fn();
  vi.mocked(events.netActivity.listen).mockImplementationOnce(() => Promise.resolve(unlisten));
  const { unmount } = render(<StatusBar />);
  await screen.findByText("On this computer only");
  unmount();
  await vi.waitFor(() => {
    expect(unlisten).toHaveBeenCalled();
  });
});

test("status bar starts from the current activity count", async () => {
  // A request is already running when the bar opens (it missed the event).
  bus.now = 1;
  render(<StatusBar />);
  expect(await screen.findByText("Using the internet")).toBeInTheDocument();
  expect(screen.queryByText("On this computer only")).not.toBeInTheDocument();
  // Later events still take over.
  emit({ active: 0, host: "huggingface.co", purpose: null });
  expect(screen.getByText("On this computer only")).toBeInTheDocument();
});
