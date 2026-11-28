const listen = vi.hoisted(() => vi.fn());

vi.mock("../../ipc/bindings", () => ({
  commands: {},
  events: { chatStream: { listen } },
}));

import { StreamStore } from "./useChatStream";

beforeEach(() => {
  listen.mockReset();
});

test("a failed subscription is tried again on the next start", async () => {
  listen.mockRejectedValueOnce(new Error("not ready"));
  listen.mockResolvedValue(() => undefined);
  const s = new StreamStore();
  await expect(s.start()).rejects.toThrow("not ready");
  await expect(s.start()).resolves.toBeUndefined();
  expect(listen).toHaveBeenCalledTimes(2);
});

test("a working subscription is made once", async () => {
  listen.mockResolvedValue(() => undefined);
  const s = new StreamStore();
  await s.start();
  await s.start();
  expect(listen).toHaveBeenCalledTimes(1);
});
