import type { Canvas } from "../../ipc/bindings";
import { Icon } from "../../icons";
import { CopyButton } from "../chat/markdown";
import "./canvas.css";

interface CanvasPanelProps {
  canvas: Canvas;
  text: string;
  onEdit: (text: string) => void;
  onUndo: () => void;
  onSaveAs: () => void;
  onClose: () => void;
}

/** The editable document beside the chat. */
export function CanvasPanel({ canvas, text, onEdit, onUndo, onSaveAs, onClose }: CanvasPanelProps) {
  return (
    <aside className="canvas" aria-label="Canvas">
      <header className="canvas__bar">
        <h2 className="canvas__title">{canvas.title}</h2>
        <button type="button" className="text-button" disabled={!canvas.canUndo} onClick={onUndo}>
          Undo
        </button>
        <CopyButton text={text} label="Copy canvas" className="icon-button icon-button--small" />
        <button type="button" className="text-button" onClick={onSaveAs}>
          Save as…
        </button>
        <button
          type="button"
          className="icon-button icon-button--small"
          aria-label="Close canvas"
          title="Close canvas"
          onClick={onClose}
        >
          <Icon.X size={14} />
        </button>
      </header>
      <textarea
        className={"canvas__editor" + (canvas.lang ? " canvas__editor--code" : "")}
        aria-label="Canvas text"
        spellCheck={canvas.lang ? false : true}
        value={text}
        onChange={(e) => {
          onEdit(e.target.value);
        }}
      />
    </aside>
  );
}
