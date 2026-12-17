import { act, renderHook, waitFor } from "@testing-library/react";
import type { PictureAddonDownload, PictureStatus } from "../../ipc/bindings";

const bus = vi.hoisted(() => ({
  handler: null as null | ((e: { payload: PictureAddonDownload }) => void),
}));

vi.mock("../../ipc/bindings", () => ({
  commands: {
    pictureStatus: vi.fn(),
    downloadPictureAddon: vi.fn(),
    cancelPictureAddonDownload: vi.fn(),
  },
  events: {
    picturesAddonDownload: {
      listen: vi.fn((cb: (e: { payload: PictureAddonDownload }) => void) => {
        bus.handler = cb;
        return Promise.resolve(() => undefined);
      }),
    },
  },
}));

import { commands } from "../../ipc/bindings";
import { usePictureStatus } from "./usePictureStatus";

const READY: PictureStatus = {
  state: "ready",
  modelId: 1,
  modelName: "Qwen3.5 4B",
  addonBytes: null,
  message: null,
};

beforeEach(() => {
  bus.handler = null;
  vi.mocked(commands.pictureStatus).mockReset();
  vi.mocked(commands.pictureStatus).mockResolvedValue(READY);
});

test("asks whether a picture can be seen while active, and again when a download finishes", async () => {
  const { result } = renderHook(() => usePictureStatus(1, "local:1:Qwen3.5 4B", true));
  await waitFor(() => {
    expect(result.current.status).toEqual(READY);
  });
  expect(commands.pictureStatus).toHaveBeenCalledWith(1);
  await waitFor(() => {
    expect(bus.handler).not.toBeNull();
  });
  act(() => {
    bus.handler?.({
      payload: {
        modelId: 1,
        downloaded: 100,
        total: 100,
        bytesPerSec: 0,
        state: "done",
        message: null,
      },
    });
  });
  await waitFor(() => {
    expect(commands.pictureStatus).toHaveBeenCalledTimes(2);
  });
});

test("does not ask while no picture is attached", () => {
  renderHook(() => usePictureStatus(1, "local:1:Qwen3.5 4B", false));
  expect(commands.pictureStatus).not.toHaveBeenCalled();
});
