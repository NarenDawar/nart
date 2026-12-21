import { memo, useContext, useEffect, useRef, useState, type KeyboardEvent } from "react";
import {
  commands,
  type AttachmentRef,
  type Decision,
  type MessageId,
  type PictureSize,
  type ToolUse,
} from "../../ipc/bindings";
import { Icon } from "../../icons";
import { BranchSwitcher } from "./BranchSwitcher";
import { CopyButton, Markdown } from "./markdown";
import { SentPictures } from "./SentPictures";
import type { ChatMessage, ToolAsk } from "./useChatStream";
import { useReader } from "../voice/reader";
import { CanvasContext } from "../canvas/CanvasContext";
import { replyTitle } from "../canvas/title";

function SpeakerIcon() {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      width="16"
      height="16"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.6"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z" />
      <path d="M16 9a5 5 0 0 1 0 6" />
      <path d="M19.364 18.364a9 9 0 0 0 0-12.728" />
    </svg>
  );
}

function ReadAloudButton({ id, text }: { id: string; text: string }) {
  const reader = useReader(id);
  return (
    <button
      type="button"
      className="icon-button"
      aria-label={reader.speaking ? "Stop reading" : "Read aloud"}
      title={reader.speaking ? "Stop reading" : "Read aloud"}
      aria-pressed={reader.speaking}
      onClick={() => {
        reader.toggle(text);
      }}
    >
      <SpeakerIcon />
    </button>
  );
}

function canReadAloud(): boolean {
  return (window as { speechSynthesis?: SpeechSynthesis }).speechSynthesis !== undefined;
}

/** Under a reply the engine stopped at its length limit (ruling R12). */
export const MSG_LENGTH_LIMIT = "This reply stopped at its length limit.";

/** Shown for a reply cut off by the engine when no specific reason came with it. */
export const MSG_INTERRUPTED = "The model stopped while writing this reply.";

interface MessageProps {
  item: ChatMessage;
  /** A reply is being written or a send is waiting: no new branches now. */
  busy: boolean;
  /** The page's model is not available: no new versions can be written. */
  readOnly?: boolean;
  /** This reply rewrote the page's canvas: show a short line instead of its text. */
  canvas?: boolean;
  /** This reply is waiting for the send to return and memory is nearly full. */
  condensing?: boolean;
  onRegenerate: (id: MessageId) => void;
  onEdit: (id: MessageId, text: string) => void;
  onSwitch: (id: MessageId) => void;
  onRemember?: (text: string) => void;
}

function UserMessage({ item, busy, readOnly = false, onEdit, onSwitch, onRemember }: MessageProps) {
  const { message, siblings } = item;
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(message.content);
  const box = useRef<HTMLTextAreaElement>(null);
  const standIn = message.id < 0;

  useEffect(() => {
    if (!editing) return;
    const el = box.current;
    if (!el) return;
    el.focus();
    el.setSelectionRange(el.value.length, el.value.length);
  }, [editing]);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${String(el.scrollHeight)}px`;
  }, [draft, editing]);

  const save = () => {
    const text = draft.trim();
    if (text === "" || busy || readOnly) return;
    setEditing(false);
    if (text !== message.content.trim()) onEdit(message.id, text);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      save();
    } else if (e.key === "Escape") {
      e.preventDefault();
      setEditing(false);
    }
  };

  if (editing) {
    return (
      <div className="msg msg--user msg--editing">
        <div className="bubble bubble--editing">
          <textarea
            ref={box}
            className="bubble__input"
            aria-label="Edit message"
            rows={1}
            value={draft}
            onChange={(e) => {
              setDraft(e.target.value);
            }}
            onKeyDown={onKeyDown}
          />
          <div className="bubble__edit-actions">
            <span className="bubble__hint">Saved as a new version. The original stays.</span>
            <button
              type="button"
              className="text-button"
              onClick={() => {
                setEditing(false);
              }}
            >
              Cancel
            </button>
            <button
              type="button"
              className="text-button text-button--primary"
              disabled={busy || readOnly || draft.trim() === ""}
              onClick={save}
            >
              Send
            </button>
          </div>
        </div>
      </div>
    );
  }

  const pictures = item.attachments.filter(
    (a): a is AttachmentRef & { picture: PictureSize } => a.picture !== null,
  );
  const files = item.attachments.filter((a) => a.picture === null);

  return (
    <div className="msg msg--user">
      <div className="msg__stack">
        {pictures.length > 0 && <SentPictures pictures={pictures} />}
        {files.length > 0 && (
          <ul className="sentfiles" aria-label="Attached files">
            {files.map((a) => (
              <li key={a.id} className="sentfile" title={a.filename}>
                <Icon.Paperclip size={12} />
                <span>{a.filename}</span>
              </li>
            ))}
          </ul>
        )}
        <div className="bubble">{message.content}</div>
      </div>
      {!standIn && (
        <div className="msg__tools">
          {siblings.count > 1 && (
            <BranchSwitcher siblings={siblings} onSwitch={onSwitch} disabled={busy} />
          )}
          <div className="msg__actions">
            <CopyButton text={message.content} />
            {onRemember !== undefined && (
              <button
                type="button"
                className="icon-button"
                aria-label="Remember this about you"
                title="Remember this about you"
                onClick={() => {
                  onRemember(message.content);
                }}
              >
                <Icon.BookmarkPlus size={16} />
              </button>
            )}
            <button
              type="button"
              className="icon-button"
              aria-label="Edit"
              title="Edit"
              disabled={busy || readOnly}
              onClick={() => {
                setDraft(message.content);
                setEditing(true);
              }}
            >
              <Icon.Pencil />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

function ToolLine({ use }: { use: ToolUse }) {
  const [open, setOpen] = useState(false);
  return (
    <li className="tools__item">
      <button
        type="button"
        className="thought__toggle"
        aria-expanded={open}
        onClick={() => {
          setOpen((v) => !v);
        }}
      >
        <Icon.ChevronRight size={14} className="thought__chevron" />
        <span>
          {use.label}
          {!use.ok ? " — didn't work" : ""}
        </span>
      </button>
      {open && <pre className="tools__output">{use.output}</pre>}
    </li>
  );
}

function ToolAskCard({ replyId, ask }: { replyId: MessageId; ask: ToolAsk }) {
  const [answeredCall, setAnsweredCall] = useState<string | null>(null);
  const allowOnce = useRef<HTMLButtonElement>(null);
  const answered = answeredCall === ask.callId;

  useEffect(() => {
    allowOnce.current?.focus();
  }, [ask.callId]);

  const answer = async (decision: Decision) => {
    if (answered) return;
    setAnsweredCall(ask.callId);
    try {
      await commands.answerToolAsk(replyId, ask.callId, decision);
    } catch {
      // The card stays until the reply moves on.
    }
  };

  return (
    <div className="ask" role="group" aria-label="Allow this?">
      <p className="ask__title">
        <strong>{ask.server}</strong> wants to use <code>{ask.tool}</code>
      </p>
      <pre className="tools__output ask__args">{ask.arguments}</pre>
      <div className="ask__actions">
        <button
          ref={allowOnce}
          type="button"
          className="text-button text-button--primary"
          disabled={answered}
          onClick={() => {
            void answer("once");
          }}
        >
          Allow once
        </button>
        <button
          type="button"
          className="text-button"
          disabled={answered}
          onClick={() => {
            void answer("always");
          }}
        >
          Always allow
        </button>
        <button
          type="button"
          className="text-button"
          disabled={answered}
          onClick={() => {
            void answer("deny");
          }}
        >
          Don't allow
        </button>
      </div>
    </div>
  );
}

function AssistantMessage({
  item,
  busy,
  readOnly = false,
  canvas = false,
  condensing,
  onRegenerate,
  onSwitch,
}: MessageProps) {
  const { message, siblings, errorText, lengthLimited } = item;
  const ctx = useContext(CanvasContext);
  const [open, setOpen] = useState(false);
  const [toolsOpen, setToolsOpen] = useState(false);
  const [shown, setShown] = useState(false);
  const streaming = message.status === "streaming";
  const failed = message.status === "interrupted" || message.status === "error";
  const empty = message.content.trim() === "";
  const standIn = message.id < 0;
  const reasoning =
    message.reasoning !== null && message.reasoning.trim() !== "" ? message.reasoning : null;
  const seconds = Math.max(1, Math.round((message.thoughtMs ?? 0) / 1000));
  const thoughtLabel =
    streaming && empty
      ? "Thinking"
      : message.thoughtMs === null
        ? "Thought"
        : `Thought for ${String(seconds)} s`;

  return (
    <div className="msg msg--assistant" data-status={message.status}>
      {reasoning !== null && (
        <div className="thought">
          <button
            type="button"
            className="thought__toggle"
            aria-expanded={open}
            onClick={() => {
              setOpen((v) => !v);
            }}
          >
            <Icon.ChevronRight size={14} className="thought__chevron" />
            <span>{thoughtLabel}</span>
          </button>
          {open && (
            <div className="thought__text">
              <Markdown text={reasoning} />
            </div>
          )}
        </div>
      )}
      {message.toolUses.length > 0 && (
        <div className="tools">
          <button
            type="button"
            className="thought__toggle"
            aria-expanded={toolsOpen}
            onClick={() => {
              setToolsOpen((v) => !v);
            }}
          >
            <Icon.ChevronRight size={14} className="thought__chevron" />
            <span>
              {message.toolUses.length === 1
                ? "Used a tool"
                : `Used ${String(message.toolUses.length)} tools`}
            </span>
          </button>
          {toolsOpen && (
            <ul className="tools__list">
              {message.toolUses.map((u, i) => (
                <ToolLine key={i} use={u} />
              ))}
            </ul>
          )}
        </div>
      )}
      {item.ask != null && <ToolAskCard replyId={message.id} ask={item.ask} />}
      <div className="reply" data-streaming={streaming} data-empty={empty}>
        {canvas ? (
          <>
            <p className="msg__canvas">
              Updated the canvas
              <button
                type="button"
                className="text-button"
                onClick={() => {
                  ctx?.reopen();
                }}
              >
                Open canvas
              </button>
              <button
                type="button"
                className="text-button"
                aria-expanded={shown}
                onClick={() => {
                  setShown((s) => !s);
                }}
              >
                {shown ? "Hide reply" : "Show reply"}
              </button>
            </p>
            {shown && <Markdown text={message.content} />}
          </>
        ) : (
          <>
            {!empty && <Markdown text={message.content} />}
            {streaming && empty && (
              <p className="reply__waiting">
                {condensing ? "Condensing earlier messages to make room" : null}
                <span className="caret" aria-hidden="true" />
              </p>
            )}
          </>
        )}
      </div>
      {lengthLimited && message.status === "complete" && (
        <p className="reply__note">{MSG_LENGTH_LIMIT}</p>
      )}
      {failed && (
        <div className="reply__problem">
          <p>{errorText ?? MSG_INTERRUPTED}</p>
          <button
            type="button"
            className="text-button text-button--primary"
            disabled={busy || readOnly}
            onClick={() => {
              onRegenerate(message.id);
            }}
          >
            Try again
          </button>
        </div>
      )}
      {!streaming && !standIn && (
        <div className="msg__tools">
          {siblings.count > 1 && (
            <BranchSwitcher siblings={siblings} onSwitch={onSwitch} disabled={busy} />
          )}
          {message.status === "stopped" && <span className="msg__status">Stopped</span>}
          <div className="msg__actions">
            {!empty && <CopyButton text={message.content} />}
            {!empty && canReadAloud() && (
              <ReadAloudButton id={String(message.id)} text={message.content} />
            )}
            {!empty && ctx !== null && (
              <button
                type="button"
                className="icon-button"
                aria-label="Open in canvas"
                title="Open in canvas"
                onClick={() => {
                  ctx.openInCanvas(replyTitle(message.content), null, message.content);
                }}
              >
                <Icon.Columns />
              </button>
            )}
            {!failed && (
              <button
                type="button"
                className="icon-button"
                aria-label="Write again"
                title="Write again"
                disabled={busy || readOnly}
                onClick={() => {
                  onRegenerate(message.id);
                }}
              >
                <Icon.Refresh />
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

/** One message: a user bubble in the sans, or a reply in the reading serif. */
export const Message = memo(function Message(props: MessageProps) {
  return props.item.message.role === "user" ? (
    <UserMessage {...props} />
  ) : (
    <AssistantMessage {...props} />
  );
});
