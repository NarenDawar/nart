import { act, renderHook, waitFor } from "@testing-library/react";
import type { SpeechModelDownload, SpeechModelStatus } from "../../ipc/bindings";

const bus = vi.hoisted(() => ({
  handler: null as null | ((e: { payload: SpeechModelDownload }) => void),
}));

vi.mock("../../ipc/bindings", () => ({
  commands: {
    speechModelStatus: vi.fn(),
    downloadSpeechModel: vi.fn(),
    cancelSpeechModelDownload: vi.fn(),
  },
  events: {
    voiceModelDownload: {
      listen: vi.fn((cb: (e: { payload: SpeechModelDownload }) => void) => {
        bus.handler = cb;
        return Promise.resolve(() => undefined);
      }),
    },
  },
}));

import { commands } from "../../ipc/bindings";
import { useSpeechModel } from "./useSpeechModel";

const STATUS: SpeechModelStatus = {
  installed: false,
  sizeBytes: 59_707_625,
  downloading: false,
};

beforeEach(() => {
  bus.handler = null;
  for (const f of Object.values(commands)) vi.mocked(f).mockReset();
  vi.mocked(commands.speechModelStatus).mockResolvedValue(STATUS);
  vi.mocked(commands.downloadSpeechModel).mockResolvedValue(null);
  vi.mocked(commands.cancelSpeechModelDownload).mockResolvedValue(null);
});

test("loads the status and follows download progress", async () => {
  const { result } = renderHook(() => useSpeechModel());
  await waitFor(() => {
    expect(result.current.status).toEqual(STATUS);
  });
  await waitFor(() => {
    expect(bus.handler).not.toBeNull();
  });

  act(() => {
    bus.handler?.({
      payload: {
        downloaded: 50,
        total: 100,
        bytesPerSec: 10,
        state: "running",
        message: null,
      },
    });
  });
  expect(result.current.progress?.downloaded).toBe(50);

  vi.mocked(commands.speechModelStatus).mockResolvedValue({ ...STATUS, installed: true });
  act(() => {
    bus.handler?.({
      payload: { downloaded: 100, total: 100, bytesPerSec: 0, state: "done", message: null },
    });
  });
  await waitFor(() => {
    expect(result.current.progress).toBeNull();
    expect(result.current.status?.installed).toBe(true);
  });
  expect(commands.speechModelStatus).toHaveBeenCalledTimes(2);
});

test("download and cancel call their commands; failures show the message", async () => {
  const { result } = renderHook(() => useSpeechModel());
  await waitFor(() => {
    expect(result.current.status).not.toBeNull();
  });
  act(() => {
    result.current.download();
  });
  expect(commands.downloadSpeechModel).toHaveBeenCalledTimes(1);

  act(() => {
    result.current.cancel();
  });
  expect(commands.cancelSpeechModelDownload).toHaveBeenCalledTimes(1);

  vi.mocked(commands.downloadSpeechModel).mockRejectedValue({
    kind: "io",
    message: "The download could not start.",
  });
  act(() => {
    result.current.download();
  });
  await waitFor(() => {
    expect(result.current.error).toBe("The download could not start.");
  });
});
