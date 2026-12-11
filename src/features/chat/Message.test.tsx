import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Message } from "./Message";
import type { ChatMessage } from "./useChatStream";
import type { MessageStatus, Role } from "../../ipc/bindings";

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
    },
    siblings: { index: 0, count: 1, ids: [7] },
    attachments: [],
    marker: null,
    errorText: null,
  };
}

const noop = () => undefined;
const handlers = { onRegenerate: noop, onEdit: noop, onSwitch: noop, busy: false };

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
      { id: 1, filename: "budget.csv", byteSize: 120 },
      { id: 2, filename: "notes.md", byteSize: 40 },
    ],
  };
  render(<Message item={withFiles} {...handlers} />);
  const list = screen.getByRole("list", { name: "Attached files" });
  expect(list).toHaveTextContent("budget.csv");
  expect(list).toHaveTextContent("notes.md");
  expect(screen.getByText("What changed?")).toBeInTheDocument();
});
