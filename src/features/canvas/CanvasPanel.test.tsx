import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Canvas } from "../../ipc/bindings";
import { CanvasPanel } from "./CanvasPanel";

function canvas(extra: Partial<Canvas> = {}): Canvas {
  return {
    conversationId: 1,
    title: "Draft",
    lang: null,
    content: "Hello",
    canUndo: false,
    open: true,
    updatedAt: 0,
    ...extra,
  };
}

test("Undo is disabled when there is nothing to undo and enabled when there is", () => {
  const { rerender } = render(
    <CanvasPanel
      canvas={canvas({ canUndo: false })}
      text="Hello"
      onEdit={() => undefined}
      onUndo={() => undefined}
      onSaveAs={() => undefined}
      onClose={() => undefined}
    />,
  );
  expect(screen.getByRole("button", { name: "Undo" })).toBeDisabled();

  rerender(
    <CanvasPanel
      canvas={canvas({ canUndo: true })}
      text="Hello"
      onEdit={() => undefined}
      onUndo={() => undefined}
      onSaveAs={() => undefined}
      onClose={() => undefined}
    />,
  );
  expect(screen.getByRole("button", { name: "Undo" })).toBeEnabled();
});

test("typing in the editor reports the new text", async () => {
  const user = userEvent.setup();
  const onEdit = vi.fn();
  render(
    <CanvasPanel
      canvas={canvas()}
      text="Hello"
      onEdit={onEdit}
      onUndo={() => undefined}
      onSaveAs={() => undefined}
      onClose={() => undefined}
    />,
  );
  await user.type(screen.getByRole("textbox", { name: "Canvas text" }), "!");
  expect(onEdit).toHaveBeenLastCalledWith("Hello!");
});

test("Close canvas asks to close", async () => {
  const user = userEvent.setup();
  const onClose = vi.fn();
  render(
    <CanvasPanel
      canvas={canvas()}
      text="Hello"
      onEdit={() => undefined}
      onUndo={() => undefined}
      onSaveAs={() => undefined}
      onClose={onClose}
    />,
  );
  await user.click(screen.getByRole("button", { name: "Close canvas" }));
  expect(onClose).toHaveBeenCalledTimes(1);
});
