import { useLayoutEffect, useRef, type KeyboardEvent, type RefObject } from "react";
import type { MemoryView } from "../../ipc/bindings";
import { Icon } from "../../icons";

interface ComposerProps {
  value: string;
  onChange: (text: string) => void;
  onSend: (text: string) => void;
  onStop: () => void;
  /** A reply is being written: the button stops it. */
  streaming: boolean;
  /** A send is waiting for its result (it cannot be stopped yet). */
  pending: boolean;
  memory: MemoryView | null;
  /** The page is not ready (loading or failed to open): nothing can be sent. */
  blocked?: boolean;
  /** Show the one-line memory explanation (off while a more specific notice shows). */
  explainFull?: boolean;
  inputRef?: RefObject<HTMLTextAreaElement | null>;
}

/** Share of memory in use, 0 to 100. */
export function memoryPercent(m: MemoryView): number {
  if (m.capacity <= 0) return 100;
  return Math.min(100, Math.max(0, Math.round((m.used / m.capacity) * 100)));
}

export function memoryIsFull(m: MemoryView | null): boolean {
  return m !== null && m.state.kind !== "ok";
}

const MAX_HEIGHT_PX = 240;

export function Composer({
  value,
  onChange,
  onSend,
  onStop,
  streaming,
  pending,
  memory,
  blocked = false,
  explainFull = true,
  inputRef,
}: ComposerProps) {
  const own = useRef<HTMLTextAreaElement | null>(null);
  const box = inputRef ?? own;
  const canSend = value.trim() !== "" && !streaming && !pending && !blocked;

  // Grow with the text up to a limit, then scroll.
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${String(Math.min(el.scrollHeight, MAX_HEIGHT_PX))}px`;
  }, [value, box]);

  const submit = () => {
    if (!canSend) return;
    onSend(value);
    onChange("");
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      submit();
    } else if (e.key === "Escape" && streaming) {
      e.preventDefault();
      onStop();
    }
  };

  const full = memoryIsFull(memory);

  return (
    <div className="composer">
      {full && explainFull && (
        <p className="composer__warning">
          Memory is getting full. Older messages will be condensed to make room, and nothing is
          deleted.
        </p>
      )}
      <div className="composer__field" data-busy={pending || streaming}>
        <button
          type="button"
          className="icon-button"
          aria-label="Attach a file"
          title="Attaching files is not available yet"
          disabled
        >
          <Icon.Paperclip />
        </button>
        <textarea
          ref={box}
          className="composer__input"
          aria-label="Message"
          placeholder="Write something"
          rows={1}
          value={value}
          onChange={(e) => {
            onChange(e.target.value);
          }}
          onKeyDown={onKeyDown}
        />
        {memory && (
          <span className="composer__meta" data-state={full ? "warn" : "ok"}>
            {memoryPercent(memory)}% memory used
          </span>
        )}
        {streaming ? (
          <button
            type="button"
            className="send-button"
            data-kind="stop"
            aria-label="Stop writing"
            title="Stop writing (Esc)"
            onClick={onStop}
          >
            <Icon.Stop size={14} />
          </button>
        ) : (
          <button
            type="button"
            className="send-button"
            aria-label="Send"
            title="Send (Enter)"
            aria-busy={pending}
            disabled={!canSend}
            onClick={submit}
          >
            <Icon.ArrowUp />
          </button>
        )}
      </div>
    </div>
  );
}
