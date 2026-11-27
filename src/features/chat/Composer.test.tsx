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
