import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import type { ChatStream, Message, Thread } from "../../ipc/bindings";

// A fake event bus in place of Tauri's `chat://stream`.
const bus = vi.hoisted(() => ({ handler: null as null | ((e: { payload: unknown }) => void) }));

vi.mock("../../ipc/bindings", () => ({
  commands: {
    sendMessage: vi.fn(),
    regenerate: vi.fn(),
    editMessage: vi.fn(),
    stopGeneration: vi.fn(),
    getThread: vi.fn(),
    switchBranch: vi.fn(),
  },
  events: {
    chatStream: {
      listen: vi.fn((cb: (e: { payload: unknown }) => void) => {
        bus.handler = cb;
        return Promise.resolve(() => undefined);
      }),
    },
  },
}));

import { commands } from "../../ipc/bindings";
import { ChatView } from "./ChatView";
import { resetStreamStore } from "./useChatStream";

const emit = (p: Omit<ChatStream, "lengthLimited"> & { lengthLimited?: boolean }) => {
  act(() => {
    bus.handler?.({ payload: { lengthLimited: false, ...p } });
  });
};

function msg(
  id: number,
  role: "user" | "assistant",
  content: string,
  parentId: number | null,
): Message {
  return {
    id,
    conversationId: 1,
    parentId,
    role,
    content,
    status: "complete",
    modelId: null,
    tokenCount: null,
    createdAt: id,
  };
}

function thread(messages: Message[], extra: Partial<Thread> = {}): Thread {
  return {
    conversationId: 1,
    title: "Weekend",
    leafId: messages.at(-1)?.id ?? null,
    messages: messages.map((m) => ({ message: m, siblings: { index: 0, count: 1, ids: [m.id] } })),
    condensations: [],
    memory: { used: 46, capacity: 100, state: { kind: "ok" } },
    ...extra,
  };
}

beforeEach(() => {
  resetStreamStore();
  bus.handler = null;
  vi.mocked(commands.getThread).mockReset();
  vi.mocked(commands.sendMessage).mockReset();
});

test("streaming tokens append to the last assistant message", async () => {
  const user = userEvent.setup();
  const before = thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]);
  vi.mocked(commands.getThread).mockResolvedValue(before);
  // The first token arrives before the command result: it must be buffered.
  vi.mocked(commands.sendMessage).mockImplementation(() => {
    emit({ assistantMessageId: 4, kind: "token", text: "Two" });
    return Promise.resolve({ conversationId: 1, userMessageId: 3, assistantMessageId: 4 });
  });

  render(<ChatView conversationId={1} />);
  expect(await screen.findByText("Hi there.")).toBeInTheDocument();

  // While the reply is written the thread reloads with what is saved so far.
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([
      msg(1, "user", "Hello", null),
      msg(2, "assistant", "Hi there.", 1),
      msg(3, "user", "Any towns?", 2),
      { ...msg(4, "assistant", "", 3), status: "streaming" },
    ]),
  );
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Any towns?{Enter}");
  expect(commands.sendMessage).toHaveBeenCalledWith(1, 2, "Any towns?", []);
  expect(screen.getByText("Any towns?")).toBeInTheDocument();

  emit({ assistantMessageId: 4, kind: "token", text: " towns" });
  emit({ assistantMessageId: 4, kind: "token", text: " fit." });
  expect(await screen.findByText("Two towns fit.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Stop writing" })).toBeInTheDocument();

  // Events for a message not on this page are ignored.
  emit({ assistantMessageId: 99, kind: "token", text: "elsewhere" });

  vi.mocked(commands.getThread).mockResolvedValue(
    thread([
      msg(1, "user", "Hello", null),
      msg(2, "assistant", "Hi there.", 1),
      msg(3, "user", "Any towns?", 2),
      msg(4, "assistant", "Two towns fit.", 3),
    ]),
  );
  emit({ assistantMessageId: 4, kind: "done", text: null });
  expect(await screen.findByRole("button", { name: "Send" })).toBeInTheDocument();
  expect(screen.getByText("Two towns fit.")).toBeInTheDocument();

  // The title comes after the reply is done and saved: it must not bring the
  // finished reply back as "still being written".
  await waitFor(() => {
    expect(document.querySelector('[data-status="streaming"]')).toBeNull();
  });
  emit({ assistantMessageId: 4, kind: "title", text: "Towns" });
  await new Promise((r) => setTimeout(r, 50));
  expect(document.querySelector('[data-status="streaming"]')).toBeNull();
  expect(screen.queryByText(/elsewhere/)).not.toBeInTheDocument();
});

test("a refused send puts the text back and shows the plain reason", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(thread([]));
  vi.mocked(commands.sendMessage).mockRejectedValue({
    kind: "engine_unavailable",
    message: "No model is running yet. Choose a model, then try again.",
  });
  render(<ChatView conversationId={1} />);
  const box = await screen.findByRole("textbox", { name: "Message" });
  await user.type(box, "Hello{Enter}");
  expect(await screen.findByText(/No model is running yet/)).toBeInTheDocument();
  expect(screen.queryByText(/engine_unavailable/)).not.toBeInTheDocument();
  expect(box).toHaveValue("Hello");
});

test("a new page shows three starter prompts that fill the composer", async () => {
  const user = userEvent.setup();
  render(<ChatView conversationId={null} />);
  const starters = screen.getAllByRole("button", { name: /^Start with:/ });
  expect(starters).toHaveLength(3);
  await user.click(starters[0] as HTMLElement);
  expect(screen.getByRole("textbox", { name: "Message" })).not.toHaveValue("");
});

function Page() {
  const [id, setId] = useState<number | null>(null);
  return <ChatView conversationId={id} onCreated={setId} />;
}

test("after a stop on a new page, writing again can be stopped too", async () => {
  const user = userEvent.setup();
  const stopped = { ...msg(2, "assistant", "Once upon", 1), status: "stopped" as const };
  vi.mocked(commands.sendMessage).mockResolvedValue({
    conversationId: 1,
    userMessageId: 1,
    assistantMessageId: 2,
  });
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([
      msg(1, "user", "A story", null),
      { ...msg(2, "assistant", "", 1), status: "streaming" },
    ]),
  );
  render(<Page />);
  await user.type(screen.getByRole("textbox", { name: "Message" }), "A story{Enter}");
  emit({ assistantMessageId: 2, kind: "token", text: "Once upon" });
  expect(await screen.findByRole("button", { name: "Stop writing" })).toBeInTheDocument();

  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "A story", null), stopped]),
  );
  emit({ assistantMessageId: 2, kind: "stopped", text: null });
  emit({ assistantMessageId: 2, kind: "title", text: "A fox story" });
  const again = await screen.findByRole("button", { name: "Write again" });
  vi.mocked(commands.regenerate).mockResolvedValue({
    conversationId: 1,
    userMessageId: 1,
    assistantMessageId: 3,
  });
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([
      msg(1, "user", "A story", null),
      { ...msg(3, "assistant", "", 1), status: "streaming" },
    ]),
  );
  await user.click(again);
  emit({ assistantMessageId: 3, kind: "token", text: "In a forest" });
  expect(await screen.findByText("In a forest")).toBeInTheDocument();
  expect(await screen.findByRole("button", { name: "Stop writing" })).toBeInTheDocument();
});

test("the length-limit flag on done shows a note under that reply", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(thread([]));
  vi.mocked(commands.sendMessage).mockResolvedValue({
    conversationId: 1,
    userMessageId: 1,
    assistantMessageId: 2,
  });
  render(<ChatView conversationId={1} />);
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Go on", null), { ...msg(2, "assistant", "", 1), status: "streaming" }]),
  );
  await user.type(await screen.findByRole("textbox", { name: "Message" }), "Go on{Enter}");
  emit({ assistantMessageId: 2, kind: "token", text: "On and on" });
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Go on", null), msg(2, "assistant", "On and on", 1)]),
  );
  emit({ assistantMessageId: 2, kind: "done", text: null, lengthLimited: true });
  expect(await screen.findByText("This reply stopped at its length limit.")).toBeInTheDocument();
});

function Switcher() {
  const [id, setId] = useState<number | null>(null);
  return (
    <>
      <button
        type="button"
        onClick={() => {
          setId(1);
        }}
      >
        open P
      </button>
      <button
        type="button"
        onClick={() => {
          setId(2);
        }}
      >
        open Q
      </button>
      <ChatView conversationId={id} onCreated={setId} />
    </>
  );
}

function pageThread(id: number, messages: Message[]): Thread {
  return {
    ...thread(messages.map((m) => ({ ...m, conversationId: id }))),
    conversationId: id,
  };
}

test("a page made earlier this session starts clean when visited mid-stream elsewhere", async () => {
  const user = userEvent.setup();
  const p = [msg(1, "user", "First", null), msg(2, "assistant", "P answer", 1)];
  vi.mocked(commands.getThread).mockImplementation((c) =>
    Promise.resolve(
      c === 1
        ? pageThread(1, p)
        : pageThread(2, [
            msg(10, "user", "Q question", null),
            msg(11, "assistant", "Q answer", 10),
          ]),
    ),
  );
  // Create page P from a blank page and let its reply finish.
  vi.mocked(commands.sendMessage).mockResolvedValueOnce({
    conversationId: 1,
    userMessageId: 1,
    assistantMessageId: 2,
  });
  render(<Switcher />);
  await user.type(screen.getByRole("textbox", { name: "Message" }), "First{Enter}");
  emit({ assistantMessageId: 2, kind: "token", text: "P answer" });
  emit({ assistantMessageId: 2, kind: "done", text: null });
  expect(await screen.findByRole("button", { name: "Send" })).toBeInTheDocument();

  // Page Q: start a reply and leave it streaming, with a warning showing.
  await user.click(screen.getByRole("button", { name: "open Q" }));
  expect(await screen.findByText("Q answer")).toBeInTheDocument();
  vi.mocked(commands.sendMessage).mockImplementationOnce(() => {
    emit({ assistantMessageId: 13, kind: "warning", text: "Memory is almost full on Q." });
    return Promise.resolve({ conversationId: 2, userMessageId: 12, assistantMessageId: 13 });
  });
  await user.type(screen.getByRole("textbox", { name: "Message" }), "More{Enter}");
  emit({ assistantMessageId: 13, kind: "token", text: "Streaming on Q" });
  expect(await screen.findByRole("button", { name: "Stop writing" })).toBeInTheDocument();
  expect(screen.getByText("Memory is almost full on Q.")).toBeInTheDocument();

  // Back to P: nothing from Q comes along, and P can be written on.
  await user.click(screen.getByRole("button", { name: "open P" }));
  expect(await screen.findByText("P answer")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Stop writing" })).not.toBeInTheDocument();
  expect(screen.queryByText("Memory is almost full on Q.")).not.toBeInTheDocument();
  expect(screen.queryByText("Streaming on Q")).not.toBeInTheDocument();
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Back on P");
  expect(screen.getByRole("button", { name: "Send" })).toBeEnabled();
});

test("leaving a page while its send is pending does not lock the next page", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockImplementation((c) =>
    Promise.resolve(
      c === 1
        ? pageThread(1, [msg(1, "user", "First", null), msg(2, "assistant", "P answer", 1)])
        : pageThread(2, [
            msg(10, "user", "Q question", null),
            msg(11, "assistant", "Q answer", 10),
          ]),
    ),
  );
  vi.mocked(commands.sendMessage).mockResolvedValueOnce({
    conversationId: 1,
    userMessageId: 1,
    assistantMessageId: 2,
  });
  render(<Switcher />);
  await user.type(screen.getByRole("textbox", { name: "Message" }), "First{Enter}");
  emit({ assistantMessageId: 2, kind: "done", text: null });
  expect(await screen.findByRole("button", { name: "Send" })).toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "open Q" }));
  expect(await screen.findByText("Q answer")).toBeInTheDocument();
  let finish: (r: {
    conversationId: number;
    userMessageId: number;
    assistantMessageId: number;
  }) => void = () => undefined;
  vi.mocked(commands.sendMessage).mockImplementationOnce(
    () =>
      new Promise((r) => {
        finish = r;
      }),
  );
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Condense first{Enter}");
  expect(screen.getByRole("button", { name: "Send" })).toHaveAttribute("aria-busy", "true");

  await user.click(screen.getByRole("button", { name: "open P" }));
  expect(await screen.findByText("P answer")).toBeInTheDocument();
  act(() => {
    finish({ conversationId: 2, userMessageId: 12, assistantMessageId: 13 });
  });
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Still free");
  const send = screen.getByRole("button", { name: "Send" });
  expect(send).toHaveAttribute("aria-busy", "false");
  expect(send).toBeEnabled();
});

test("nothing is sent while a page is loading or failed to open", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockReturnValue(new Promise(() => undefined));
  const { unmount } = render(<ChatView conversationId={1} />);
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Too early{Enter}");
  expect(commands.sendMessage).not.toHaveBeenCalled();
  expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
  unmount();

  vi.mocked(commands.getThread).mockRejectedValue({ kind: "database", message: "It broke." });
  render(<ChatView conversationId={1} />);
  expect(await screen.findByText(/could not be opened/)).toBeInTheDocument();
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Still no{Enter}");
  expect(commands.sendMessage).not.toHaveBeenCalled();
  expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
});
