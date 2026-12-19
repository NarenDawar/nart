const listen = vi.hoisted(() => vi.fn());
const getThread = vi.hoisted(() => vi.fn());

vi.mock("../../ipc/bindings", () => ({
  commands: { getThread },
  events: { chatStream: { listen } },
}));

import { act, renderHook, waitFor } from "@testing-library/react";
import { StreamStore, resetStreamStore, useChatStream } from "./useChatStream";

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

test("a tool event during streaming adds the use to the merged message", async () => {
  resetStreamStore();
  const thread = {
    conversationId: 1,
    title: "Tools",
    leafId: 4,
    messages: [
      {
        message: {
          id: 4,
          conversationId: 1,
          parentId: 3,
          role: "assistant" as const,
          content: "",
          status: "streaming" as const,
          modelId: null,
          tokenCount: null,
          createdAt: 0,
          reasoning: null,
          thoughtMs: null,
          toolUses: [],
        },
        siblings: { index: 0, count: 1, ids: [4] },
        attachments: [],
        sources: [],
        marker: null,
      },
    ],
    condensations: [],
    memory: null,
  };
  getThread.mockResolvedValue(thread);
  let handler: ((e: { payload: unknown }) => void) | null = null;
  listen.mockImplementation((cb: (e: { payload: unknown }) => void) => {
    handler = cb;
    return Promise.resolve(() => undefined);
  });
  const { result } = renderHook(() => useChatStream(1));
  await waitFor(() => {
    expect(result.current.thread).not.toBeNull();
  });
  await waitFor(() => {
    expect(handler).not.toBeNull();
  });
  const send = (text: string) => {
    act(() => {
      handler?.({
        payload: { assistantMessageId: 4, kind: "tool", text, lengthLimited: false },
      });
    });
  };
  send(JSON.stringify({ name: "calculate", label: "Calculated 6*7", output: "42", ok: true }));
  await waitFor(() => {
    expect(result.current.thread?.messages[0]?.message.toolUses).toEqual([
      { name: "calculate", label: "Calculated 6*7", output: "42", ok: true },
    ]);
  });
  send("not json");
  await waitFor(() => {
    expect(result.current.thread?.messages[0]?.message.toolUses).toHaveLength(1);
  });
});

test("a tool ask sets ask on the streaming message and the next tool event clears it", async () => {
  resetStreamStore();
  const thread = {
    conversationId: 1,
    title: "Tools",
    leafId: 4,
    messages: [
      {
        message: {
          id: 4,
          conversationId: 1,
          parentId: 3,
          role: "assistant" as const,
          content: "",
          status: "streaming" as const,
          modelId: null,
          tokenCount: null,
          createdAt: 0,
          reasoning: null,
          thoughtMs: null,
          toolUses: [],
        },
        siblings: { index: 0, count: 1, ids: [4] },
        attachments: [],
        sources: [],
        marker: null,
      },
    ],
    condensations: [],
    memory: null,
  };
  getThread.mockResolvedValue(thread);
  let handler: ((e: { payload: unknown }) => void) | null = null;
  listen.mockImplementation((cb: (e: { payload: unknown }) => void) => {
    handler = cb;
    return Promise.resolve(() => undefined);
  });
  const { result } = renderHook(() => useChatStream(1));
  await waitFor(() => {
    expect(result.current.thread).not.toBeNull();
  });
  await waitFor(() => {
    expect(handler).not.toBeNull();
  });
  const send = (kind: string, text: string) => {
    act(() => {
      handler?.({
        payload: { assistantMessageId: 4, kind, text, lengthLimited: false },
      });
    });
  };
  const ask = {
    callId: "call-1",
    server: "files",
    tool: "list_directory",
    arguments: '{"path":"C:\\\\Users"}',
  };
  send("toolask", JSON.stringify(ask));
  await waitFor(() => {
    expect(result.current.thread?.messages[0]?.ask).toEqual(ask);
  });
  send(
    "tool",
    JSON.stringify({ name: "list_directory", label: "Listed files", output: "a", ok: true }),
  );
  await waitFor(() => {
    expect(result.current.thread?.messages[0]?.ask).toBeNull();
  });
});
