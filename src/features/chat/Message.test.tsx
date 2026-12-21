import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { MessageStatus, Role, ToolUse } from "../../ipc/bindings";

vi.mock("../../ipc/bindings", () => ({
  commands: { answerToolAsk: vi.fn(), getSettings: vi.fn() },
}));

import { commands } from "../../ipc/bindings";
import { CanvasContext } from "../canvas/CanvasContext";
import { Message } from "./Message";
import { Markdown } from "./markdown";
import type { ChatMessage, ToolAsk } from "./useChatStream";

beforeEach(() => {
  vi.mocked(commands.answerToolAsk).mockReset();
  vi.mocked(commands.getSettings).mockReset();
  vi.mocked(commands.getSettings).mockResolvedValue({
    theme: "system",
    textSize: "medium",
    readingWidth: "medium",
    updateChecks: false,
    showAdvanced: false,
    toolsEnabled: true,
    contextOverride: null,
    searxngUrl: null,
    voiceInputDevice: "",
    voiceReadVoice: "Microsoft Zira",
    voiceReadRate: 1.0,
  });
});

afterEach(() => {
  Reflect.deleteProperty(window, "speechSynthesis");
  vi.unstubAllGlobals();
});

function installSpeech() {
  const speak = vi.fn();
  const cancel = vi.fn();
  const voice = {
    name: "Microsoft Zira",
    lang: "en-US",
    localService: true,
    default: true,
  } as SpeechSynthesisVoice;
  const synth = {
    speak,
    cancel,
    getVoices: () => [voice],
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  };
  Object.defineProperty(window, "speechSynthesis", { configurable: true, value: synth });
  class Utterance {
    text: string;
    voice: SpeechSynthesisVoice | null = null;
    rate = 1;
    onend: (() => void) | null = null;
    onerror: (() => void) | null = null;
    constructor(text: string) {
      this.text = text;
    }
  }
  vi.stubGlobal("SpeechSynthesisUtterance", Utterance);
  return { speak, cancel, voice };
}

function item(role: Role, content: string, status: MessageStatus = "complete"): ChatMessage {
  return {
    message: {
      id: 7,
      conversationId: 1,
      parentId: 6,
      role,
      content,
      status,
      modelId: null,
      tokenCount: null,
      createdAt: 0,
      reasoning: null,
      thoughtMs: null,
      toolUses: [],
    },
    siblings: { index: 0, count: 1, ids: [7] },
    attachments: [],
    sources: [],
    canvas: false,
    marker: null,
    errorText: null,
  };
}

const noop = () => undefined;
const handlers = { onRegenerate: noop, onEdit: noop, onSwitch: noop, busy: false };

function withReasoning(
  reasoning: string | null,
  thoughtMs: number | null,
  content = "An answer",
  status: MessageStatus = "complete",
): ChatMessage {
  const base = item("assistant", content, status);
  return { ...base, message: { ...base.message, reasoning, thoughtMs } };
}

test("interrupted message offers Try again", async () => {
  const user = userEvent.setup();
  const onRegenerate = vi.fn();
  render(
    <Message
      {...handlers}
      onRegenerate={onRegenerate}
      item={item("assistant", "Half a reply", "interrupted")}
    />,
  );
  expect(screen.getByText("Half a reply")).toBeInTheDocument();
  expect(screen.getByText(/stopped while writing this reply/)).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Try again" }));
  expect(onRegenerate).toHaveBeenCalledWith(7);
});

test("a failed reply shows the plain error it came with", () => {
  const failed = { ...item("assistant", "", "error"), errorText: "The model ran out of memory." };
  render(<Message {...handlers} item={failed} />);
  expect(screen.getByText("The model ran out of memory.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
});

test("assistant replies render in the reading serif", () => {
  render(<Message {...handlers} item={item("assistant", "Two towns fit.")} />);
  expect(screen.getByText("Two towns fit.").closest(".reply")).not.toBeNull();
});

test("a reply shows how long it thought and reveals the thinking", async () => {
  const user = userEvent.setup();
  render(<Message {...handlers} item={withReasoning("abc", 12_000)} />);
  const toggle = screen.getByRole("button", { name: "Thought for 12 s" });
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  expect(screen.queryByText("abc")).not.toBeInTheDocument();
  await user.click(toggle);
  expect(toggle).toHaveAttribute("aria-expanded", "true");
  expect(screen.getByText("abc")).toBeInTheDocument();
});

test("a short thought rounds up to one second", () => {
  render(<Message {...handlers} item={withReasoning("abc", 300)} />);
  expect(screen.getByRole("button", { name: "Thought for 1 s" })).toBeInTheDocument();
});

test("a reply that is still thinking says Thinking", () => {
  render(<Message {...handlers} item={withReasoning("working…", null, "", "streaming")} />);
  expect(screen.getByRole("button", { name: "Thinking" })).toBeInTheDocument();
});

test("a reply without thinking has no Thought button", () => {
  render(<Message {...handlers} item={withReasoning(null, null)} />);
  expect(screen.queryByRole("button", { name: /Thought/ })).not.toBeInTheDocument();
});

test("user messages render as a sans bubble with edit", () => {
  render(<Message {...handlers} item={item("user", "Somewhere quiet")} />);
  const text = screen.getByText("Somewhere quiet");
  expect(text.closest(".reply")).toBeNull();
  expect(text.closest(".bubble")).not.toBeNull();
  expect(screen.getByRole("button", { name: "Edit" })).toBeInTheDocument();
});

test("a reply stopped at its length limit says so", () => {
  const cut = { ...item("assistant", "A long answer"), lengthLimited: true };
  render(<Message {...handlers} item={cut} />);
  expect(screen.getByText("This reply stopped at its length limit.")).toBeInTheDocument();
});

test("a sent message lists the files it came with, by name", () => {
  const withFiles: ChatMessage = {
    ...item("user", "What changed?"),
    attachments: [
      { id: 1, filename: "budget.csv", byteSize: 120, picture: null },
      { id: 2, filename: "notes.md", byteSize: 40, picture: null },
    ],
  };
  render(<Message item={withFiles} {...handlers} />);
  const list = screen.getByRole("list", { name: "Attached files" });
  expect(list).toHaveTextContent("budget.csv");
  expect(list).toHaveTextContent("notes.md");
  expect(screen.getByText("What changed?")).toBeInTheDocument();
});

test("a user message offers Remember when the page can save facts", async () => {
  const user = userEvent.setup();
  const onRemember = vi.fn();
  render(<Message {...handlers} onRemember={onRemember} item={item("user", "Somewhere quiet")} />);

  await user.click(screen.getByRole("button", { name: "Remember this about you" }));

  expect(onRemember).toHaveBeenCalledWith("Somewhere quiet");
});

test("assistant replies have no Remember button", () => {
  render(<Message {...handlers} onRemember={noop} item={item("assistant", "Two towns fit.")} />);
  expect(screen.queryByRole("button", { name: "Remember this about you" })).not.toBeInTheDocument();
});

test("Read aloud reads the reply, never its thinking, and toggles to Stop reading", async () => {
  const user = userEvent.setup();
  const { speak, cancel, voice } = installSpeech();
  render(<Message {...handlers} item={withReasoning("private thoughts", 1000, "An answer")} />);
  const button = screen.getByRole("button", { name: "Read aloud" });
  await user.click(button);
  expect(speak).toHaveBeenCalledTimes(1);
  expect(speak).toHaveBeenCalledWith(
    expect.objectContaining({ text: "An answer", voice, rate: 1 }),
  );
  expect(screen.getByRole("button", { name: "Stop reading" })).toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "Stop reading" }));
  expect(cancel).toHaveBeenCalled();
  expect(screen.getByRole("button", { name: "Read aloud" })).toBeInTheDocument();
});

test("Read aloud is hidden without speechSynthesis", () => {
  Reflect.deleteProperty(window, "speechSynthesis");
  render(<Message {...handlers} item={item("assistant", "An answer")} />);
  expect(screen.queryByRole("button", { name: "Read aloud" })).not.toBeInTheDocument();
});

function withTools(tools: ToolUse[], content = "An answer"): ChatMessage {
  const base = item("assistant", content);
  return { ...base, message: { ...base.message, toolUses: tools } };
}

test("a reply shows the tools it used and reveals their labels and output", async () => {
  const user = userEvent.setup();
  render(
    <Message
      {...handlers}
      item={withTools([
        { name: "calculate", label: "Calculated 6*7", output: "42", ok: true },
        { name: "read_file", label: "Read notes.md", output: "hello", ok: true },
      ])}
    />,
  );
  const toggle = screen.getByRole("button", { name: "Used 2 tools" });
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  expect(screen.queryByText("Calculated 6*7")).not.toBeInTheDocument();
  await user.click(toggle);
  expect(screen.getByText("Calculated 6*7")).toBeInTheDocument();
  expect(screen.getByText("Read notes.md")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Calculated 6*7" }));
  expect(screen.getByText("42")).toBeInTheDocument();
});

test("a failed tool use says it did not work", async () => {
  const user = userEvent.setup();
  render(
    <Message
      {...handlers}
      item={withTools([{ name: "read_file", label: "Read notes.md", output: "nope", ok: false }])}
    />,
  );
  await user.click(screen.getByRole("button", { name: "Used a tool" }));
  expect(screen.getByRole("button", { name: /Read notes\.md.*didn't work/ })).toBeInTheDocument();
});

test("a reply without tool uses shows no Used text", () => {
  render(<Message {...handlers} item={item("assistant", "An answer")} />);
  expect(screen.queryByText(/Used/)).not.toBeInTheDocument();
});

function withAsk(ask: ToolAsk, content = "An answer"): ChatMessage {
  const base = item("assistant", content, "streaming");
  return { ...base, ask };
}

test("a pending tool ask shows the approval card and focuses Allow once", () => {
  render(
    <Message
      {...handlers}
      item={withAsk({
        callId: "call-1",
        server: "files",
        tool: "list_directory",
        arguments: '{"path":"C:\\\\Users"}',
      })}
    />,
  );
  const card = screen.getByRole("group", { name: "Allow this?" });
  expect(within(card).getByText("files")).toBeInTheDocument();
  expect(within(card).getByText("list_directory")).toBeInTheDocument();
  expect(within(card).getByText('{"path":"C:\\\\Users"}')).toBeInTheDocument();
  expect(within(card).getByRole("button", { name: "Allow once" })).toHaveFocus();
});

test("each approval button answers with its decision and disables the card", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.answerToolAsk).mockResolvedValue(true);
  const answers = [
    ["Allow once", "once"],
    ["Always allow", "always"],
    ["Don't allow", "deny"],
  ] as const;
  for (const [label, decision] of answers) {
    vi.mocked(commands.answerToolAsk).mockClear();
    const { unmount } = render(
      <Message
        {...handlers}
        item={withAsk({
          callId: `call-${decision}`,
          server: "files",
          tool: "read_file",
          arguments: "{}",
        })}
      />,
    );
    const card = screen.getByRole("group", { name: "Allow this?" });
    await user.click(within(card).getByRole("button", { name: label }));
    expect(commands.answerToolAsk).toHaveBeenCalledWith(7, `call-${decision}`, decision);
    expect(within(card).getByRole("button", { name: "Allow once" })).toBeDisabled();
    expect(within(card).getByRole("button", { name: "Always allow" })).toBeDisabled();
    expect(within(card).getByRole("button", { name: "Don't allow" })).toBeDisabled();
    unmount();
  }
});

test("a canvas reply shows the short line and reveals the reply on request", async () => {
  const user = userEvent.setup();
  const reply: ChatMessage = { ...item("assistant", "The full new reply"), canvas: true };
  render(<Message {...handlers} canvas item={reply} />);
  expect(screen.getByText("Updated the canvas")).toBeInTheDocument();
  expect(screen.queryByText("The full new reply")).not.toBeInTheDocument();
  const show = screen.getByRole("button", { name: "Show reply" });
  expect(show).toHaveAttribute("aria-expanded", "false");
  await user.click(show);
  expect(screen.getByText("The full new reply")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Hide reply" })).toHaveAttribute(
    "aria-expanded",
    "true",
  );
});

test("a reply offers Open in canvas inside a canvas provider", async () => {
  const user = userEvent.setup();
  const openInCanvas = vi.fn();
  render(
    <CanvasContext.Provider value={{ openInCanvas, reopen: vi.fn() }}>
      <Message {...handlers} item={item("assistant", "Two towns fit.")} />
    </CanvasContext.Provider>,
  );
  await user.click(screen.getByRole("button", { name: "Open in canvas" }));
  expect(openInCanvas).toHaveBeenCalledWith("Two towns fit.", null, "Two towns fit.");
});

test("a code block offers Open in canvas only inside a canvas provider", async () => {
  const user = userEvent.setup();
  const md = "Try this:\n\n```python\nx = 1\n```";
  const { unmount } = render(<Markdown text={md} />);
  expect(screen.queryByRole("button", { name: "Open in canvas" })).not.toBeInTheDocument();
  unmount();

  const openInCanvas = vi.fn();
  render(
    <CanvasContext.Provider value={{ openInCanvas, reopen: vi.fn() }}>
      <Markdown text={md} />
    </CanvasContext.Provider>,
  );
  await user.click(screen.getByRole("button", { name: "Open in canvas" }));
  expect(openInCanvas).toHaveBeenCalledWith("python code", "python", "x = 1");
});
