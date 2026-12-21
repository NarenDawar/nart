import { act, renderHook, waitFor } from "@testing-library/react";
import type { VoiceLevel } from "../../ipc/bindings";

const bus = vi.hoisted(() => ({
  level: null as null | ((e: { payload: VoiceLevel }) => void),
  limit: null as null | ((e: { payload: Record<string, never> }) => void),
}));

vi.mock("../../ipc/bindings", () => ({
  commands: {
    startDictation: vi.fn(),
    stopDictation: vi.fn(),
    cancelDictation: vi.fn(),
  },
  events: {
    voiceLevel: {
      listen: vi.fn((cb: (e: { payload: VoiceLevel }) => void) => {
        bus.level = cb;
        return Promise.resolve(() => undefined);
      }),
    },
    voiceLimit: {
      listen: vi.fn((cb: (e: { payload: Record<string, never> }) => void) => {
        bus.limit = cb;
        return Promise.resolve(() => undefined);
      }),
    },
  },
}));

import { commands } from "../../ipc/bindings";
import { useDictation } from "./useDictation";

beforeEach(() => {
  bus.level = null;
  bus.limit = null;
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.startDictation).mockResolvedValue(null);
  vi.mocked(commands.stopDictation).mockResolvedValue({ text: "hello", limitReached: false });
  vi.mocked(commands.cancelDictation).mockResolvedValue(null);
});

test("start records, level and elapsed follow, stop hands the text to onText", async () => {
  const onText = vi.fn();
  const { result } = renderHook(() => useDictation(onText));
  await waitFor(() => {
    expect(bus.level).not.toBeNull();
  });
  vi.useFakeTimers();
  try {
    act(() => {
      result.current.start();
    });
    expect(commands.startDictation).toHaveBeenCalled();
    expect(result.current.state).toBe("recording");

    act(() => {
      bus.level?.({ payload: { level: 0.5 } });
      vi.advanceTimersByTime(3000);
    });
    expect(result.current.level).toBe(0.5);
    expect(result.current.elapsed).toBe(3);

    let text: string | null = null;
    await act(async () => {
      text = await result.current.stop();
    });
    expect(text).toBe("hello");
    expect(onText).toHaveBeenCalledWith("hello");
    expect(result.current.state).toBe("idle");
  } finally {
    vi.useRealTimers();
  }
});

test("empty text says nothing was caught and does not call onText", async () => {
  vi.mocked(commands.stopDictation).mockResolvedValue({ text: "", limitReached: false });
  const onText = vi.fn();
  const { result } = renderHook(() => useDictation(onText));
  await waitFor(() => {
    expect(bus.limit).not.toBeNull();
  });
  act(() => {
    result.current.start();
  });
  await act(async () => {
    await result.current.stop();
  });
  expect(result.current.error).toBe("Didn't catch anything.");
  expect(result.current.state).toBe("idle");
  expect(onText).not.toHaveBeenCalled();
});

test("the limit event stops and transcribes by itself", async () => {
  const onText = vi.fn();
  const { result } = renderHook(() => useDictation(onText));
  await waitFor(() => {
    expect(bus.limit).not.toBeNull();
  });
  act(() => {
    result.current.start();
  });
  act(() => {
    bus.limit?.({ payload: {} });
  });
  await waitFor(() => {
    expect(commands.stopDictation).toHaveBeenCalled();
    expect(onText).toHaveBeenCalledWith("hello");
  });
  expect(result.current.state).toBe("idle");
});

test("an error from start shows its message", async () => {
  vi.mocked(commands.startDictation).mockRejectedValue({
    kind: "voice",
    message: "Nart can't find a microphone.",
  });
  const { result } = renderHook(() => useDictation());
  await waitFor(() => {
    expect(bus.limit).not.toBeNull();
  });
  act(() => {
    result.current.start();
  });
  await waitFor(() => {
    expect(result.current.error).toBe("Nart can't find a microphone.");
  });
  expect(result.current.state).toBe("idle");
});

test("cancel stops without transcribing", async () => {
  const { result } = renderHook(() => useDictation());
  await waitFor(() => {
    expect(bus.limit).not.toBeNull();
  });
  act(() => {
    result.current.start();
  });
  act(() => {
    result.current.cancel();
  });
  expect(commands.cancelDictation).toHaveBeenCalled();
  expect(result.current.state).toBe("idle");
});
