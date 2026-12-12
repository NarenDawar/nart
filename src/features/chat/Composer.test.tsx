import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { Composer } from "./Composer";
import type { MemoryView } from "../../ipc/bindings";

const memory: MemoryView = { used: 46, capacity: 100, state: { kind: "ok" } };

function Harness(props: {
  onSend?: (t: string) => void;
  onStop?: () => void;
  streaming?: boolean;
  memory?: MemoryView | null;
  think?: boolean;
  canThink?: boolean;
  onThinkChange?: (on: boolean) => void;
}) {
  const [value, setValue] = useState("");
  return (
    <Composer
      value={value}
      onChange={setValue}
      onSend={props.onSend ?? (() => undefined)}
      onStop={props.onStop ?? (() => undefined)}
      streaming={props.streaming ?? false}
      pending={false}
      memory={props.memory === undefined ? memory : props.memory}
      think={props.think ?? false}
      onThinkChange={props.onThinkChange ?? (() => undefined)}
      canThink={props.canThink ?? true}
    />
  );
}

test("composer shows memory used", () => {
  render(<Harness />);
  expect(screen.getByText("46% memory used")).toBeInTheDocument();
});

test("composer hides memory when no model can measure it", () => {
  render(<Harness memory={null} />);
  expect(screen.queryByText(/memory used/)).not.toBeInTheDocument();
});

test("composer explains a nearly full memory in one line", () => {
  render(<Harness memory={{ used: 83, capacity: 100, state: { kind: "warn" } }} />);
  expect(screen.getByText("83% memory used")).toBeInTheDocument();
  expect(screen.getByText(/condensed to make room/)).toBeInTheDocument();
});

test("Enter sends, Shift+Enter adds a line, Esc stops", async () => {
  const user = userEvent.setup();
  const onSend = vi.fn();
  const onStop = vi.fn();
  const { rerender } = render(<Harness onSend={onSend} onStop={onStop} />);
  const box = screen.getByRole("textbox", { name: "Message" });

  await user.type(box, "first line{Shift>}{Enter}{/Shift}second");
  expect(box).toHaveValue("first line\nsecond");
  expect(onSend).not.toHaveBeenCalled();

  await user.keyboard("{Enter}");
  expect(onSend).toHaveBeenCalledWith("first line\nsecond");
  expect(box).toHaveValue("");

  rerender(<Harness onSend={onSend} onStop={onStop} streaming />);
  await user.click(screen.getByRole("textbox", { name: "Message" }));
  await user.keyboard("{Escape}");
  expect(onStop).toHaveBeenCalledOnce();
  expect(screen.getByRole("button", { name: "Stop writing" })).toBeInTheDocument();
});

test("an empty message is not sent", async () => {
  const user = userEvent.setup();
  const onSend = vi.fn();
  render(<Harness onSend={onSend} />);
  await user.type(screen.getByRole("textbox", { name: "Message" }), "   {Enter}");
  expect(onSend).not.toHaveBeenCalled();
  expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
});

test("a file chip names the file and its tokens and is removed from the keyboard", async () => {
  const user = userEvent.setup();
  const onRemoveFile = vi.fn();
  render(
    <Composer
      value="hi"
      onChange={() => undefined}
      onSend={() => undefined}
      onStop={() => undefined}
      streaming={false}
      pending={false}
      memory={memory}
      think={false}
      onThinkChange={() => undefined}
      canThink={true}
      files={[{ id: 3, filename: "budget.csv", tokens: 12_345, byteSize: 9, tooBig: null }]}
      onRemoveFile={onRemoveFile}
      onAttach={() => undefined}
    />,
  );
  expect(screen.getByText("budget.csv")).toBeInTheDocument();
  expect(screen.getByText("12,345 tokens")).toBeInTheDocument();
  await user.tab(); // the chips come before the field, so the first stop is Remove
  expect(screen.getByRole("button", { name: "Remove budget.csv" })).toHaveFocus();
  await user.keyboard("{Enter}");
  expect(onRemoveFile).toHaveBeenCalledWith(3);
});

test("the Think button shows its state and toggles", async () => {
  const user = userEvent.setup();
  const onThinkChange = vi.fn();
  const { rerender } = render(<Harness onThinkChange={onThinkChange} />);
  const button = screen.getByRole("button", { name: "Think" });
  expect(button).toHaveAttribute("aria-pressed", "false");
  await user.click(button);
  expect(onThinkChange).toHaveBeenCalledWith(true);

  rerender(<Harness think onThinkChange={onThinkChange} />);
  expect(screen.getByRole("button", { name: "Think" })).toHaveAttribute("aria-pressed", "true");
});

test("a model that cannot think hides the Think button", () => {
  render(<Harness canThink={false} />);
  expect(screen.queryByRole("button", { name: "Think" })).not.toBeInTheDocument();
});
