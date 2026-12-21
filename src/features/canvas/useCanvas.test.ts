import { act, renderHook, waitFor } from "@testing-library/react";
import type { Canvas, ChatStream } from "../../ipc/bindings";

const bus = vi.hoisted(() => ({
  handler: null as null | ((e: { payload: ChatStream }) => void),
}));

vi.mock("../../ipc/bindings", () => ({
  commands: {
    getCanvas: vi.fn(),
    openCanvas: vi.fn(),
    saveCanvas: vi.fn(),
    setCanvasOpen: vi.fn(),
    undoCanvas: vi.fn(),
    attachCanvas: vi.fn(),
    saveCanvasFile: vi.fn(),
  },
  events: {
    chatStream: {
      listen: vi.fn((cb: (e: { payload: ChatStream }) => void) => {
        bus.handler = cb;
        return Promise.resolve(() => undefined);
      }),
    },
  },
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({ save: vi.fn() }));

import { commands } from "../../ipc/bindings";
import { SAVE_DELAY_MS, useCanvas } from "./useCanvas";

function canvas(extra: Partial<Canvas> = {}): Canvas {
  return {
    conversationId: 1,
    title: "Draft",
    lang: null,
    content: "Hello",
    canUndo: false,
    open: true,
    updatedAt: 0,
    ...extra,
  };
}

beforeEach(() => {
  vi.useRealTimers();
  bus.handler = null;
  vi.mocked(commands.getCanvas).mockReset().mockResolvedValue(null);
  vi.mocked(commands.openCanvas).mockReset();
  vi.mocked(commands.saveCanvas).mockReset().mockResolvedValue(null);
  vi.mocked(commands.setCanvasOpen).mockReset().mockResolvedValue(null);
  vi.mocked(commands.undoCanvas).mockReset();
  vi.mocked(commands.attachCanvas).mockReset();
  vi.mocked(commands.saveCanvasFile).mockReset().mockResolvedValue(null);
});

afterEach(() => {
  vi.useRealTimers();
});

test("loads the canvas for the page", async () => {
  const c = canvas();
  vi.mocked(commands.getCanvas).mockResolvedValue(c);
  const { result } = renderHook(() => useCanvas(1));
  await waitFor(() => {
    expect(result.current.canvas).toEqual(c);
  });
  expect(commands.getCanvas).toHaveBeenCalledWith(1);
  expect(result.current.text).toBe("Hello");
  expect(result.current.isOpen).toBe(true);
});

test("two edits within the delay save once with the last text", async () => {
  vi.useFakeTimers();
  vi.mocked(commands.getCanvas).mockResolvedValue(canvas());
  const { result } = renderHook(() => useCanvas(1));
  await act(async () => {
    await Promise.resolve();
  });
  expect(result.current.canvas).toEqual(canvas());

  act(() => {
    result.current.edit("one");
  });
  act(() => {
    vi.advanceTimersByTime(200);
  });
  act(() => {
    result.current.edit("two");
  });
  expect(commands.saveCanvas).not.toHaveBeenCalled();

  await act(async () => {
    vi.advanceTimersByTime(SAVE_DELAY_MS);
    await Promise.resolve();
  });
  expect(commands.saveCanvas).toHaveBeenCalledTimes(1);
  expect(commands.saveCanvas).toHaveBeenCalledWith(1, "two");
  expect(result.current.text).toBe("two");
});

test("a canvas stream event reloads the canvas and updates the text", async () => {
  vi.mocked(commands.getCanvas)
    .mockResolvedValueOnce(canvas())
    .mockResolvedValueOnce(canvas({ content: "New text", canUndo: true }));
  const { result } = renderHook(() => useCanvas(1));
  await waitFor(() => {
    expect(result.current.text).toBe("Hello");
  });
  await waitFor(() => {
    expect(bus.handler).not.toBeNull();
  });

  await act(async () => {
    bus.handler?.({
      payload: { assistantMessageId: 2, kind: "canvas", text: null, lengthLimited: false },
    });
    await Promise.resolve();
  });
  await waitFor(() => {
    expect(result.current.text).toBe("New text");
  });
  expect(commands.getCanvas).toHaveBeenCalledTimes(2);
});

test("undo sets the text from the result", async () => {
  vi.mocked(commands.getCanvas).mockResolvedValue(canvas());
  vi.mocked(commands.undoCanvas).mockResolvedValue(canvas({ content: "Old", canUndo: true }));
  const { result } = renderHook(() => useCanvas(1));
  await waitFor(() => {
    expect(result.current.canvas).toEqual(canvas());
  });

  await act(async () => {
    await result.current.undo();
  });
  expect(commands.undoCanvas).toHaveBeenCalledWith(1);
  expect(result.current.text).toBe("Old");
  expect(result.current.canvas?.content).toBe("Old");
});
