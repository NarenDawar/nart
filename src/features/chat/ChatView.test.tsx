import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import type {
  ChatStream,
  LibraryView,
  Message,
  PageModel,
  Preset,
  SwitchMarker,
  Thread,
} from "../../ipc/bindings";

// A fake event bus in place of Tauri's `chat://stream`.
const bus = vi.hoisted(() => ({ handlers: [] as ((e: { payload: unknown }) => void)[] }));
const summonBus = vi.hoisted(() => ({
  handler: null as null | ((e: { payload: unknown }) => void),
}));

vi.mock("../../ipc/bindings", () => ({
  commands: {
    sendMessage: vi.fn(),
    regenerate: vi.fn(),
    editMessage: vi.fn(),
    stopGeneration: vi.fn(),
    getThread: vi.fn(),
    switchBranch: vi.fn(),
    attachFile: vi.fn(),
    attachPicture: vi.fn(),
    attachmentPicture: vi.fn(),
    pictureStatus: vi.fn(),
    downloadPictureAddon: vi.fn(),
    cancelPictureAddonDownload: vi.fn(),
    dropAttachment: vi.fn(),
    pageRoom: vi.fn(),
    getCanvas: vi.fn(),
    openCanvas: vi.fn(),
    saveCanvas: vi.fn(),
    setCanvasOpen: vi.fn(),
    undoCanvas: vi.fn(),
    attachCanvas: vi.fn(),
    saveCanvasFile: vi.fn(),
    getPageModel: vi.fn(),
    setPageModel: vi.fn(),
    webAvailable: vi.fn(),
    libraryView: vi.fn(),
    listPresets: vi.fn(),
    getPagePreset: vi.fn(),
    setPagePreset: vi.fn(),
    remoteStatus: vi.fn(),
    useLocalForPage: vi.fn(),
    netActivityNow: vi.fn(() => Promise.resolve(0)),
    openProjectFile: vi.fn(() => Promise.resolve(null)),
  },
  events: {
    netActivity: {
      listen: vi.fn(() => Promise.resolve(() => undefined)),
    },
    chatStream: {
      listen: vi.fn((cb: (e: { payload: unknown }) => void) => {
        bus.handlers.push(cb);
        return Promise.resolve(() => {
          const i = bus.handlers.indexOf(cb);
          if (i >= 0) bus.handlers.splice(i, 1);
        });
      }),
    },
    picturesAddonDownload: {
      listen: vi.fn(() => Promise.resolve(() => undefined)),
    },
    summonShown: {
      listen: vi.fn((cb: (e: { payload: unknown }) => void) => {
        summonBus.handler = cb;
        return Promise.resolve(() => undefined);
      }),
    },
  },
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(), save: vi.fn() }));

import { open } from "@tauri-apps/plugin-dialog";
import { commands } from "../../ipc/bindings";
import { ChatView } from "./ChatView";
import { resetStreamStore } from "./useChatStream";
import { StatusBar } from "../../app/StatusBar";
import { resetRemoteActivity } from "../remote/remoteActivity";

const emit = (p: Omit<ChatStream, "lengthLimited"> & { lengthLimited?: boolean }) => {
  act(() => {
    for (const handler of [...bus.handlers]) handler({ payload: { lengthLimited: false, ...p } });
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
    reasoning: null,
    thoughtMs: null,
    toolUses: [],
  };
}

function thread(messages: Message[], extra: Partial<Thread> = {}): Thread {
  return {
    conversationId: 1,
    title: "Weekend",
    leafId: messages.at(-1)?.id ?? null,
    messages: messages.map((m) => ({
      message: m,
      siblings: { index: 0, count: 1, ids: [m.id] },
      attachments: [],
      sources: [],
      canvas: false,
      marker: null,
    })),
    condensations: [],
    memory: { used: 46, capacity: 100, state: { kind: "ok" } },
    ...extra,
  };
}

const GB = 1024 ** 3;

function installed(id: number, name: string, isDefault: boolean) {
  return {
    id,
    name,
    file: `${name}.gguf`,
    repo: "unsloth/x",
    quant: "Q4_K_M",
    sizeBytes: 2 * GB,
    license: "Apache-2.0",
    installedAt: 0,
    lastUsed: null,
    isDefault,
    filePresent: true,
    seesPictures: false,
    addonReady: false,
    addonBytes: null,
  };
}

const LIBRARY: LibraryView = {
  catalog: [
    {
      model: {
        id: "qwen3.5-4b-q4km",
        name: "Qwen3.5 4B",
        blurb: "",
        sizeBytes: 2 * GB,
        license: "Apache-2.0",
        paramsB: 4,
        seesPictures: false,
        addonBytes: null,
      },
      badge: "runs_well",
      badgeLabel: "Runs well",
      estTokensPerSec: 31,
      installed: true,
    },
    {
      model: {
        id: "qwen3.5-9b-q4km",
        name: "Qwen3.5 9B",
        blurb: "",
        sizeBytes: 5 * GB,
        license: "Apache-2.0",
        paramsB: 9,
        seesPictures: false,
        addonBytes: null,
      },
      badge: "runs_slowly",
      badgeLabel: "Runs, but slowly",
      estTokensPerSec: 13,
      installed: true,
    },
  ],
  installed: [installed(1, "Qwen3.5 4B", true), installed(2, "Qwen3.5 9B", false)],
  modelDir: "C:/models",
};

const pageModel = (name: string, modelId: number | null): PageModel => ({
  place: "local",
  modelId,
  name,
  thinks: true,
  available: true,
  message: null,
  fallback: null,
  reachable: null,
});

const BALANCED: Preset = {
  id: 1,
  name: "Balanced",
  builtin: true,
  systemPrompt: "",
  temperature: 0.7,
  topP: 0.9,
  topK: 40,
  minP: 0.05,
  repeatPenalty: 1.1,
  maxTokens: null,
  contextSize: null,
};

beforeEach(() => {
  resetStreamStore();
  resetRemoteActivity();
  vi.mocked(commands.remoteStatus).mockReset().mockResolvedValue(null);
  vi.mocked(commands.useLocalForPage).mockReset();
  bus.handlers = [];
  summonBus.handler = null;
  vi.mocked(commands.getPageModel).mockReset().mockResolvedValue(pageModel("Qwen3.5 4B", null));
  vi.mocked(commands.setPageModel).mockReset();
  vi.mocked(commands.webAvailable)
    .mockReset()
    .mockResolvedValue({ available: false, provider: "DuckDuckGo" });
  vi.mocked(commands.libraryView).mockReset().mockResolvedValue(structuredClone(LIBRARY));
  vi.mocked(commands.listPresets)
    .mockReset()
    .mockResolvedValue([BALANCED, { ...BALANCED, id: 2, name: "Precise" }]);
  vi.mocked(commands.getPagePreset).mockReset().mockResolvedValue(BALANCED);
  vi.mocked(commands.setPagePreset).mockReset();
  vi.mocked(commands.getThread).mockReset();
  vi.mocked(commands.sendMessage).mockReset();
  vi.mocked(commands.attachFile).mockReset();
  vi.mocked(commands.dropAttachment).mockReset().mockResolvedValue(undefined);
  vi.mocked(commands.getCanvas).mockReset().mockResolvedValue(null);
  vi.mocked(commands.openCanvas).mockReset();
  vi.mocked(commands.saveCanvas).mockReset().mockResolvedValue(null);
  vi.mocked(commands.setCanvasOpen).mockReset().mockResolvedValue(null);
  vi.mocked(commands.undoCanvas).mockReset();
  vi.mocked(commands.attachCanvas).mockReset();
  vi.mocked(commands.saveCanvasFile).mockReset().mockResolvedValue(null);
  vi.mocked(open).mockReset();
  vi.mocked(commands.pageRoom).mockReset().mockResolvedValue({ room: 3100, limit: 3100 });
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
  expect(commands.sendMessage).toHaveBeenCalledWith(1, 2, "Any towns?", [], false, false, null);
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
  // On the page, and read out in full to screen readers.
  const page = within(screen.getByRole("list", { name: "Messages" }));
  expect(page.getByText("Two towns fit.")).toBeInTheDocument();
  expect(screen.getAllByText("Two towns fit.")).toHaveLength(2);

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

/** `room` is free now; `limit` is the most one message can hold after condensing. */
function info(id: number, filename: string, tokens: number, room: number, limit = room) {
  return { id, filename, tokens, byteSize: 2048, room, limit, picture: null };
}

async function pickFile(user: ReturnType<typeof userEvent.setup>, path: string) {
  vi.mocked(open).mockResolvedValueOnce([path]);
  await user.click(screen.getByRole("button", { name: "Attach a file" }));
}

test("attachment_too_big_is_blocked", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(thread([]));
  vi.mocked(commands.attachFile).mockResolvedValue(info(5, "report.txt", 9400, 3100));
  render(<ChatView conversationId={1} />);
  await screen.findByRole("textbox", { name: "Message" });

  await pickFile(user, "/docs/report.txt");
  expect(commands.attachFile).toHaveBeenCalledWith("/docs/report.txt", 1, null);
  expect(await screen.findByText("Too big: needs 9,400, room for 3,100")).toBeInTheDocument();
  expect(screen.getByText("Try a smaller file, or start a new page.")).toBeInTheDocument();

  await user.type(screen.getByRole("textbox", { name: "Message" }), "Summarize this");
  expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
  await user.keyboard("{Enter}");
  expect(commands.sendMessage).not.toHaveBeenCalled();

  // Removing the chip (the app forgets the file too) unblocks the send.
  await user.click(screen.getByRole("button", { name: "Remove report.txt" }));
  expect(commands.dropAttachment).toHaveBeenCalledWith(5);
  expect(screen.queryByText(/Too big/)).not.toBeInTheDocument();
  expect(screen.queryByText(/smaller file/)).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Send" })).toBeEnabled();
});

test("a file that fits only after condensing is not blocked and says so", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(thread([]));
  // 2,000 tokens, only 500 free now, but a message can hold 3,100
  vi.mocked(commands.attachFile).mockResolvedValue(info(5, "long.txt", 2000, 500, 3100));
  render(<ChatView conversationId={1} />);
  await screen.findByRole("textbox", { name: "Message" });
  await pickFile(user, "long.txt");
  expect(await screen.findByText("2,000 tokens")).toBeInTheDocument();
  expect(screen.getByText("Older messages will be condensed to make room.")).toBeInTheDocument();
  expect(screen.queryByText(/Too big/)).not.toBeInTheDocument();
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Summarize");
  expect(screen.getByRole("button", { name: "Send" })).toBeEnabled();
});

test("removing a file frees room for the one after it", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(thread([]));
  vi.mocked(commands.attachFile)
    .mockResolvedValueOnce(info(1, "a.txt", 2000, 3100))
    .mockResolvedValueOnce(info(2, "b.txt", 1500, 3100));
  render(<ChatView conversationId={1} />);
  await screen.findByRole("textbox", { name: "Message" });
  await pickFile(user, "a.txt");
  await screen.findByText("2,000 tokens");
  await pickFile(user, "b.txt");
  await screen.findByText("Too big: needs 1,500, room for 1,100");
  await user.click(screen.getByRole("button", { name: "Remove a.txt" }));
  expect(await screen.findByText("1,500 tokens")).toBeInTheDocument();
  expect(screen.queryByText(/Too big/)).not.toBeInTheDocument();
});

test("send waits while a file is being read and the chip says so", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(thread([]));
  let finish: (v: ReturnType<typeof info>) => void = () => undefined;
  vi.mocked(commands.attachFile).mockReturnValue(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  vi.mocked(commands.sendMessage).mockResolvedValue({
    conversationId: 1,
    userMessageId: 3,
    assistantMessageId: 4,
  });
  render(<ChatView conversationId={1} />);
  await screen.findByRole("textbox", { name: "Message" });
  await pickFile(user, "/docs/budget.pdf");
  expect(await screen.findByText(/Reading budget\.pdf/)).toBeInTheDocument();
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Summarize{Enter}");
  expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
  expect(commands.sendMessage).not.toHaveBeenCalled();

  finish(info(9, "budget.pdf", 800, 3100));
  expect(await screen.findByText("800 tokens")).toBeInTheDocument();
  expect(screen.queryByText(/Reading/)).not.toBeInTheDocument();
  await user.keyboard("{Enter}");
  expect(commands.sendMessage).toHaveBeenCalledWith(1, null, "Summarize", [9], false, false, null);
});

test("a picked file shows its tokens, is sent by id and then clears", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(thread([]));
  vi.mocked(commands.attachFile).mockResolvedValue(info(7, "notes.md", 1240, 3100));
  vi.mocked(commands.sendMessage).mockResolvedValue({
    conversationId: 1,
    userMessageId: 3,
    assistantMessageId: 4,
  });
  render(<ChatView conversationId={1} />);
  await screen.findByRole("textbox", { name: "Message" });

  await pickFile(user, "/docs/notes.md");
  expect(await screen.findByText("1,240 tokens")).toBeInTheDocument();
  // After the send the page reloads with the saved message and its file.
  const base = thread([
    msg(3, "user", "What is due?", null),
    { ...msg(4, "assistant", "", 3), status: "streaming" },
  ]);
  const saved: Thread = {
    ...base,
    messages: base.messages.map((m, i) =>
      i === 0
        ? { ...m, attachments: [{ id: 11, filename: "notes.md", byteSize: 2048, picture: null }] }
        : m,
    ),
  };
  vi.mocked(commands.getThread).mockResolvedValue(saved);
  await user.type(screen.getByRole("textbox", { name: "Message" }), "What is due?{Enter}");
  expect(commands.sendMessage).toHaveBeenCalledWith(
    1,
    null,
    "What is due?",
    [7],
    false,
    false,
    null,
  );
  // The row empties and the sent message names its file.
  await waitFor(() => {
    expect(screen.queryByLabelText("Files for this message")).not.toBeInTheDocument();
  });
  expect(screen.getByRole("list", { name: "Attached files" })).toHaveTextContent("notes.md");
});

test("a second file sees the room the first one left", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(thread([]));
  vi.mocked(commands.attachFile)
    .mockResolvedValueOnce(info(1, "a.txt", 2000, 3100))
    .mockResolvedValueOnce(info(2, "b.txt", 1500, 3100));
  render(<ChatView conversationId={1} />);
  await screen.findByRole("textbox", { name: "Message" });
  await pickFile(user, "a.txt");
  await screen.findByText("2,000 tokens");
  await pickFile(user, "b.txt");
  expect(await screen.findByText("Too big: needs 1,500, room for 1,100")).toBeInTheDocument();
});

test("a file that cannot be read shows a plain message naming it", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(thread([]));
  vi.mocked(commands.attachFile).mockRejectedValue({
    kind: "unsupported_file",
    message: "photo.png could not be attached. Only text, code and PDF files can be attached.",
  });
  render(<ChatView conversationId={1} />);
  await screen.findByRole("textbox", { name: "Message" });
  await pickFile(user, "photo.png");
  expect(await screen.findByRole("alert")).toHaveTextContent("photo.png could not be attached");
  expect(screen.queryByLabelText("Files for this message")).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Dismiss file message" }));
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

test("a refused send keeps the files for another try", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(thread([]));
  vi.mocked(commands.attachFile).mockResolvedValue(info(7, "notes.md", 100, 3100));
  vi.mocked(commands.sendMessage).mockRejectedValue({
    kind: "engine_unavailable",
    message: "No model is running yet. Choose a model, then try again.",
  });
  render(<ChatView conversationId={1} />);
  await screen.findByRole("textbox", { name: "Message" });
  await pickFile(user, "notes.md");
  await screen.findByText("100 tokens");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Hi{Enter}");
  expect(await screen.findByText(/No model is running/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Remove notes.md" })).toBeInTheDocument();
});

function withMarker(base: Thread, id: number, marker: SwitchMarker): Thread {
  const last = base.messages.at(-1);
  return {
    ...base,
    leafId: id,
    messages: [
      ...base.messages,
      {
        message: {
          ...msg(id, "assistant", "The model was switched here.", last?.message.id ?? null),
          role: "system",
        },
        siblings: { index: 0, count: 1, ids: [id] },
        attachments: [],
        sources: [],
        canvas: false,
        marker,
      },
    ],
  };
}

test("picker switches the page model and shows a marker", async () => {
  const user = userEvent.setup();
  const before = thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]);
  vi.mocked(commands.getThread).mockResolvedValue(before);
  vi.mocked(commands.setPageModel).mockImplementation(() => {
    vi.mocked(commands.getThread).mockResolvedValue(
      withMarker(before, 3, { switch: "model", to: "Qwen3.5 9B", where: "local" }),
    );
    vi.mocked(commands.getPageModel).mockResolvedValue(pageModel("Qwen3.5 9B", 2));
    return Promise.resolve(pageModel("Qwen3.5 9B", 2));
  });
  render(<ChatView conversationId={1} />);
  await screen.findByText("Hi there.");

  await user.click(await screen.findByRole("button", { name: "Model for this page: Qwen3.5 4B" }));
  const menu = await screen.findByRole("menu");
  // Local models first, each with its fit badge; the remote group says why it is empty.
  expect(within(menu).getByRole("menuitemradio", { name: /Qwen3\.5 9B/ })).toHaveTextContent(
    "Runs, but slowly",
  );
  expect(within(menu).getByRole("menuitem", { name: /Not connected/ })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  await user.click(within(menu).getByRole("menuitemradio", { name: /Qwen3\.5 9B/ }));

  expect(commands.setPageModel).toHaveBeenCalledWith(1, { kind: "local", modelId: 2 });
  expect(await screen.findByText("Switched to Qwen3.5 9B")).toBeInTheDocument();
  expect(
    await screen.findByRole("button", { name: "Model for this page: Qwen3.5 9B" }),
  ).toBeInTheDocument();
  // The marker is a quiet line, not a reply with tools.
  expect(screen.queryByText("The model was switched here.")).not.toBeInTheDocument();
});

test("preset and remote switches read as their own markers", async () => {
  const base = thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]);
  vi.mocked(commands.getThread).mockResolvedValue(
    withMarker(withMarker(base, 3, { switch: "preset", to: "Precise", where: "local" }), 4, {
      switch: "model",
      to: "Llama 70B",
      where: "remote",
    }),
  );
  render(<ChatView conversationId={1} />);
  expect(await screen.findByText("Preset changed to Precise")).toBeInTheDocument();
  expect(screen.getByText("Switched to remote engine: Llama 70B")).toBeInTheDocument();
});

test("the preset picker switches the page preset", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  vi.mocked(commands.setPagePreset).mockResolvedValue({ ...BALANCED, id: 2, name: "Precise" });
  render(<ChatView conversationId={1} />);
  await user.click(await screen.findByRole("button", { name: "Preset for this page: Balanced" }));
  await user.click(await screen.findByRole("menuitemradio", { name: /Precise/ }));
  expect(commands.setPagePreset).toHaveBeenCalledWith(1, 2);
});

test("Think applies to the next message only", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  vi.mocked(commands.sendMessage).mockResolvedValue({
    conversationId: 1,
    userMessageId: 3,
    assistantMessageId: 4,
  });
  render(<ChatView conversationId={1} />);
  await screen.findByText("Hi there.");
  const think = await screen.findByRole("button", { name: "Think" });
  expect(think).toHaveAttribute("aria-pressed", "false");
  await user.click(think);
  expect(screen.getByRole("button", { name: "Think" })).toHaveAttribute("aria-pressed", "true");

  await user.type(screen.getByRole("textbox", { name: "Message" }), "hard question{Enter}");
  await waitFor(() => {
    expect(commands.sendMessage).toHaveBeenCalledWith(1, 2, "hard question", [], true, false, null);
  });
  expect(screen.getByRole("button", { name: "Think" })).toHaveAttribute("aria-pressed", "false");

  emit({ assistantMessageId: 4, kind: "done", text: null });
  await screen.findByRole("button", { name: "Send" });

  await user.type(screen.getByRole("textbox", { name: "Message" }), "next{Enter}");
  await waitFor(() => {
    expect(commands.sendMessage).toHaveBeenLastCalledWith(1, 2, "next", [], false, false, null);
  });
});

test("a page whose model cannot think shows no Think button", async () => {
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  vi.mocked(commands.getPageModel).mockResolvedValue({
    ...pageModel("Qwen3.5 4B", 1),
    thinks: false,
  });
  render(<ChatView conversationId={1} />);
  await screen.findByText("Hi there.");
  await waitFor(() => {
    expect(screen.queryByRole("button", { name: "Think" })).not.toBeInTheDocument();
  });
});

test("sends web once then clears it", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.webAvailable).mockResolvedValue({
    available: true,
    provider: "DuckDuckGo",
  });
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  vi.mocked(commands.sendMessage).mockResolvedValue({
    conversationId: 1,
    userMessageId: 3,
    assistantMessageId: 4,
  });
  render(<ChatView conversationId={1} />);
  await screen.findByText("Hi there.");
  const web = await screen.findByRole("button", { name: "Web" });
  expect(web).toHaveAttribute("aria-pressed", "false");
  await user.click(web);
  expect(screen.getByRole("button", { name: "Web" })).toHaveAttribute("aria-pressed", "true");

  await user.type(screen.getByRole("textbox", { name: "Message" }), "look it up{Enter}");
  await waitFor(() => {
    expect(commands.sendMessage).toHaveBeenCalledWith(1, 2, "look it up", [], false, true, null);
  });
  expect(screen.getByRole("button", { name: "Web" })).toHaveAttribute("aria-pressed", "false");

  emit({ assistantMessageId: 4, kind: "done", text: null });
  await screen.findByRole("button", { name: "Send" });

  await user.type(screen.getByRole("textbox", { name: "Message" }), "next{Enter}");
  await waitFor(() => {
    expect(commands.sendMessage).toHaveBeenLastCalledWith(1, 2, "next", [], false, false, null);
  });
});

test("a page whose model cannot use tools shows no Web button", async () => {
  vi.mocked(commands.webAvailable).mockResolvedValue({
    available: false,
    provider: "DuckDuckGo",
  });
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  render(<ChatView conversationId={1} />);
  await screen.findByText("Hi there.");
  await waitFor(() => {
    expect(screen.queryByRole("button", { name: "Web" })).not.toBeInTheDocument();
  });
});

test("a page whose model is gone is read-only and offers the default", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  vi.mocked(commands.getPageModel).mockResolvedValue({
    place: "local",
    modelId: 9,
    name: "Llama 3.2 3B",
    thinks: true,
    available: false,
    message: "This page's model (Llama 3.2 3B) isn't available.",
    fallback: { modelId: 1, name: "Qwen3.5 4B", label: "Use Qwen3.5 4B instead" },
    reachable: null,
  });
  vi.mocked(commands.setPageModel).mockResolvedValue(pageModel("Qwen3.5 4B", 1));
  render(<ChatView conversationId={1} />);
  expect(
    await screen.findByText("This page's model (Llama 3.2 3B) isn't available."),
  ).toBeInTheDocument();
  const box = screen.getByRole("textbox", { name: "Message" });
  await user.type(box, "Hello again");
  expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
  expect(screen.getByText(/can.t reply until/i)).toBeInTheDocument();

  vi.mocked(commands.getPageModel).mockResolvedValue(pageModel("Qwen3.5 4B", 1));
  await user.click(screen.getByRole("button", { name: "Use Qwen3.5 4B instead" }));
  expect(commands.setPageModel).toHaveBeenCalledWith(1, { kind: "local", modelId: 1 });
  await vi.waitFor(() => {
    expect(screen.getByRole("button", { name: "Send" })).toBeEnabled();
  });
});

test("the picker is closed to changes while a reply is written, and shows refusals", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([
      msg(1, "user", "Hello", null),
      { ...msg(2, "assistant", "Hi", 1), status: "streaming" },
    ]),
  );
  render(<ChatView conversationId={1} />);
  expect(
    await screen.findByRole("button", { name: "Model for this page: Qwen3.5 4B" }),
  ).toBeDisabled();
  expect(screen.getByRole("button", { name: "Preset for this page: Balanced" })).toBeDisabled();

  // Once it is done, a refusal from the app is shown in plain words.
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi", 1)]),
  );
  emit({ assistantMessageId: 2, kind: "done", text: null });
  vi.mocked(commands.setPageModel).mockRejectedValue({
    kind: "busy",
    message: "Another page is writing a reply. Wait for it to finish, then switch.",
  });
  const trigger = screen.getByRole("button", { name: "Model for this page: Qwen3.5 4B" });
  await vi.waitFor(() => {
    expect(trigger).toBeEnabled();
  });
  await user.click(trigger);
  await user.click(await screen.findByRole("menuitemradio", { name: /Qwen3\.5 9B/ }));
  expect(await screen.findByRole("alert")).toHaveTextContent(/Wait for it to finish, then switch/);
});

test("a switch that returns after another page opened leaves the new page alone", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  let finish: (m: PageModel) => void = () => undefined;
  vi.mocked(commands.setPageModel).mockReturnValue(
    new Promise<PageModel>((resolve) => {
      finish = resolve;
    }),
  );
  const { rerender } = render(<ChatView conversationId={1} />);
  await user.click(await screen.findByRole("button", { name: "Model for this page: Qwen3.5 4B" }));
  await user.click(await screen.findByRole("menuitemradio", { name: /Qwen3\.5 9B/ }));
  expect(commands.setPageModel).toHaveBeenCalledWith(1, { kind: "local", modelId: 2 });

  // Page 2 opens while page 1's switch is still on its way.
  rerender(<ChatView conversationId={2} />);
  expect(
    await screen.findByRole("button", { name: "Model for this page: Qwen3.5 4B" }),
  ).toBeInTheDocument();
  await act(async () => {
    finish(pageModel("Qwen3.5 9B", 2));
    await Promise.resolve();
  });
  expect(
    screen.getByRole("button", { name: "Model for this page: Qwen3.5 4B" }),
  ).toBeInTheDocument();
  expect(
    screen.queryByRole("button", { name: "Model for this page: Qwen3.5 9B" }),
  ).not.toBeInTheDocument();
});

// ------------------------------------------------------------ remote pages

const REMOTE_MODEL = "qwen2.5-32b-instruct-q4_k_m.gguf";
const UNREACHABLE =
  "Your remote engine isn't reachable. It may have stopped. Start it again, or switch this page to a model on this computer.";

const remotePage = (reachable: boolean | null): PageModel => ({
  place: "remote",
  modelId: null,
  name: REMOTE_MODEL,
  thinks: true,
  available: true,
  message: reachable === false ? UNREACHABLE : null,
  fallback:
    reachable === false
      ? { modelId: 1, name: "Qwen3.5 4B", label: "Use Qwen3.5 4B instead" }
      : null,
  reachable,
});

test("remote page shows the not-this-computer label", async () => {
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  vi.mocked(commands.getPageModel).mockResolvedValue(remotePage(true));
  const { unmount } = render(<ChatView conversationId={1} />);
  expect(
    await screen.findByText("Replies come from your remote engine, not this computer"),
  ).toBeInTheDocument();
  unmount();

  // A local page never says it.
  vi.mocked(commands.getPageModel).mockResolvedValue(pageModel("Qwen3.5 4B", 1));
  render(<ChatView conversationId={1} />);
  expect(await screen.findByText("Hi there.")).toBeInTheDocument();
  await waitFor(() => {
    expect(commands.getPageModel).toHaveBeenCalled();
  });
  expect(
    screen.queryByText("Replies come from your remote engine, not this computer"),
  ).not.toBeInTheDocument();
});

test('status bar is not "on this computer only" during a remote reply', async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  vi.mocked(commands.getPageModel).mockResolvedValue(remotePage(true));
  // The send's own requests are over; the reply is still on its way and
  // the network door's count is zero in between.
  vi.mocked(commands.sendMessage).mockResolvedValue({
    conversationId: 1,
    userMessageId: 3,
    assistantMessageId: 4,
  });
  render(
    <>
      <StatusBar />
      <ChatView conversationId={1} />
    </>,
  );
  expect(await screen.findByText("On this computer only")).toBeInTheDocument();
  await screen.findByText("Replies come from your remote engine, not this computer");
  const box = screen.getByRole("textbox", { name: "Message" });
  await user.type(box, "More please{Enter}");
  await waitFor(() => {
    expect(screen.queryByText("On this computer only")).not.toBeInTheDocument();
  });
  expect(screen.getByText("Using your remote engine")).toBeInTheDocument();
  emit({ assistantMessageId: 4, kind: "token", text: "Sure" });
  expect(screen.queryByText("On this computer only")).not.toBeInTheDocument();
  // Once the reply ends, nothing is leaving this computer.
  emit({ assistantMessageId: 4, kind: "done", text: null });
  expect(await screen.findByText("On this computer only")).toBeInTheDocument();
});

test("unreachable engine offers switch to local, one click, with marker", async () => {
  const user = userEvent.setup();
  const partial = { ...msg(4, "assistant", "May is a good", 3), status: "interrupted" as const };
  const before = thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]);
  const after = thread([
    msg(1, "user", "Hello", null),
    msg(2, "assistant", "Hi there.", 1),
    msg(3, "user", "Is May early?", 2),
    partial,
  ]);
  const marker: SwitchMarker = { switch: "model", to: "Qwen3.5 4B", where: "local" };
  const switched = thread([], {
    ...after,
    messages: [
      ...after.messages,
      {
        message: { ...msg(5, "assistant", "", 4), role: "system" },
        siblings: { index: 0, count: 1, ids: [5] },
        attachments: [],
        sources: [],
        canvas: false,
        marker,
      },
    ],
    leafId: 5,
  });
  vi.mocked(commands.getThread).mockResolvedValue(before);
  vi.mocked(commands.getPageModel).mockResolvedValue(remotePage(true));
  vi.mocked(commands.sendMessage).mockResolvedValue({
    conversationId: 1,
    userMessageId: 3,
    assistantMessageId: 4,
  });
  vi.mocked(commands.useLocalForPage).mockResolvedValue(pageModel("Qwen3.5 4B", 1));
  render(<ChatView conversationId={1} />);
  await screen.findByText("Replies come from your remote engine, not this computer");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Is May early?{Enter}");
  await waitFor(() => {
    expect(commands.sendMessage).toHaveBeenCalled();
  });
  emit({ assistantMessageId: 4, kind: "token", text: "May is a good" });
  // The tunnel drops: the partial reply is kept and marked interrupted.
  vi.mocked(commands.getThread).mockResolvedValue(after);
  vi.mocked(commands.getPageModel).mockResolvedValue(remotePage(false));
  emit({ assistantMessageId: 4, kind: "error", text: UNREACHABLE });
  expect(await screen.findByText("May is a good")).toBeInTheDocument();
  await waitFor(() => {
    expect(document.querySelector('[data-status="interrupted"]')).not.toBeNull();
  });
  const offer = await screen.findByRole("button", {
    name: "Switch this page to a model on this computer",
  });
  expect(commands.useLocalForPage).not.toHaveBeenCalled();
  expect(commands.setPageModel).not.toHaveBeenCalled();

  // One click switches it, and the page shows the marker.
  vi.mocked(commands.getThread).mockResolvedValue(switched);
  vi.mocked(commands.getPageModel).mockResolvedValue(pageModel("Qwen3.5 4B", 1));
  await user.click(offer);
  expect(commands.useLocalForPage).toHaveBeenCalledTimes(1);
  expect(commands.useLocalForPage).toHaveBeenCalledWith(1);
  await waitFor(() => {
    expect(
      screen.queryByRole("button", { name: "Switch this page to a model on this computer" }),
    ).not.toBeInTheDocument();
  });
  expect(
    screen.queryByText("Replies come from your remote engine, not this computer"),
  ).not.toBeInTheDocument();
  expect(await screen.findByText("Switched to Qwen3.5 4B")).toBeInTheDocument();
  // The interrupted reply is still there.
  expect(screen.getByText("May is a good")).toBeInTheDocument();
});

test("a print request prints once when the page is loaded", async () => {
  const print = vi.spyOn(window, "print").mockImplementation(() => undefined);
  const raf = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
    cb(0);
    return 0;
  });
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  const onPrinted = vi.fn();
  render(<ChatView conversationId={1} printRequested printTitle="Weekend" onPrinted={onPrinted} />);

  await waitFor(() => {
    expect(print).toHaveBeenCalledTimes(1);
  });
  expect(onPrinted).toHaveBeenCalledTimes(1);
  print.mockRestore();
  raf.mockRestore();
});

test("without a print request the page is not printed", async () => {
  const print = vi.spyOn(window, "print").mockImplementation(() => undefined);
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  render(<ChatView conversationId={1} />);

  await screen.findByText("Hi there.");
  expect(print).not.toHaveBeenCalled();
  print.mockRestore();
});

test("the summon shortcut puts the cursor in the composer", async () => {
  vi.mocked(commands.getThread).mockResolvedValue(thread([]));
  render(<ChatView conversationId={1} />);
  const box = await screen.findByRole("textbox", { name: "Message" });
  box.blur();
  expect(box).not.toHaveFocus();
  act(() => {
    summonBus.handler?.({ payload: null });
  });
  expect(box).toHaveFocus();
});

test("an about event shows a chip above the composer", async () => {
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  render(<ChatView conversationId={1} />);
  await screen.findByText("Hi there.");

  emit({ assistantMessageId: 2, kind: "about", text: "Likes tea." });

  expect(await screen.findByRole("group", { name: "Remember this about you" })).toBeInTheDocument();
  expect(screen.getByRole("textbox", { name: "Fact" })).toHaveValue("Likes tea.");
});

test("Remember on a user message shows the chip prefilled", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "I am vegetarian", null), msg(2, "assistant", "Noted.", 1)]),
  );
  render(<ChatView conversationId={1} />);
  await screen.findByText("Noted.");

  expect(screen.queryByRole("textbox", { name: "Fact" })).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Remember this about you" }));

  expect(screen.getByRole("textbox", { name: "Fact" })).toHaveValue("I am vegetarian");
});

test("a reply that used folder excerpts shows them under the reply", async () => {
  const withSources = thread([
    msg(1, "user", "What did I write about tides?", null),
    msg(2, "assistant", "You wrote that the moon pulls the sea.", 1),
  ]);
  withSources.messages = withSources.messages.map((m, i) =>
    i === 0 ? { ...m, sources: [{ relPath: "notes/chapter-2.md", startLine: 14 }] } : m,
  );
  vi.mocked(commands.getThread).mockResolvedValue(withSources);

  render(<ChatView conversationId={1} pageProjectId={3} />);

  expect(await screen.findByText("From your folder:")).toBeInTheDocument();
  expect(screen.getByText("chapter-2.md")).toBeInTheDocument();
});

test("a first send on a blank project page goes into the project and says so", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.sendMessage).mockResolvedValue({
    conversationId: 5,
    userMessageId: 1,
    assistantMessageId: 2,
  });
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)], {
      conversationId: 5,
    }),
  );

  render(<ChatView conversationId={null} projectId={3} projectName="Thesis" />);

  expect(screen.getByText(/New page in Thesis/)).toBeInTheDocument();

  await user.type(screen.getByRole("textbox", { name: "Message" }), "Hello{Enter}");

  expect(commands.sendMessage).toHaveBeenCalledWith(null, null, "Hello", [], false, false, 3);
});

test("sending with an open canvas attaches it and includes it in the message", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  vi.mocked(commands.getCanvas).mockResolvedValue({
    conversationId: 1,
    title: "Draft",
    lang: null,
    content: "Hello",
    canUndo: false,
    open: true,
    updatedAt: 0,
  });
  vi.mocked(commands.attachCanvas).mockResolvedValue({
    id: 77,
    filename: "Canvas: Draft",
    tokens: 50,
    byteSize: 5,
    room: 3000,
    limit: 4000,
    picture: null,
  });
  vi.mocked(commands.sendMessage).mockResolvedValue({
    conversationId: 1,
    userMessageId: 3,
    assistantMessageId: 4,
  });
  render(<ChatView conversationId={1} />);
  await screen.findByText("Hi there.");
  expect(
    await screen.findByText(/Canvas “Draft” is sent with your next message/),
  ).toBeInTheDocument();

  await user.type(screen.getByRole("textbox", { name: "Message" }), "Make it shorter{Enter}");
  await waitFor(() => {
    expect(commands.attachCanvas).toHaveBeenCalledWith(1, 2);
  });
  await waitFor(() => {
    expect(commands.sendMessage).toHaveBeenCalledWith(
      1,
      2,
      "Make it shorter",
      [77],
      false,
      false,
      null,
    );
  });
});

test("a canvas too big for the model is refused with the exact message", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.getThread).mockResolvedValue(
    thread([msg(1, "user", "Hello", null), msg(2, "assistant", "Hi there.", 1)]),
  );
  vi.mocked(commands.getCanvas).mockResolvedValue({
    conversationId: 1,
    title: "Draft",
    lang: null,
    content: "Hello",
    canUndo: false,
    open: true,
    updatedAt: 0,
  });
  vi.mocked(commands.attachCanvas).mockResolvedValue({
    id: 88,
    filename: "Canvas: Draft",
    tokens: 5000,
    byteSize: 5000,
    room: 4000,
    limit: 4000,
    picture: null,
  });
  render(<ChatView conversationId={1} />);
  await screen.findByText("Hi there.");
  await screen.findByText(/Canvas “Draft” is sent with your next message/);

  await user.type(screen.getByRole("textbox", { name: "Message" }), "Summarize{Enter}");
  expect(
    await screen.findByText(
      "The canvas is too big for this model's memory. Shorten it, or close the canvas to send without it.",
    ),
  ).toBeInTheDocument();
  expect(commands.sendMessage).not.toHaveBeenCalled();
  expect(commands.dropAttachment).toHaveBeenCalledWith(88);
  expect(screen.getByRole("textbox", { name: "Message" })).toHaveValue("Summarize");
});
