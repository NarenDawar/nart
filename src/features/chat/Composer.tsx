import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ClipboardEvent,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import type { MemoryView, PictureStatus } from "../../ipc/bindings";
import { Icon } from "../../icons";
import { formatBytes } from "../first-run/format";
import { insertAtCaret } from "../voice/speech";
import { useDictation } from "../voice/useDictation";
import { useSpeechModel } from "../voice/useSpeechModel";
import { formatCount, tooBigText, type Chip } from "./useAttachments";

/** What the composer shows about pictures for this message. */
export interface ComposerPictures {
  status: PictureStatus | null;
  progress: { downloaded: number; total: number | null } | null;
  problem: string | null;
  onDownload: () => void;
  onCancel: () => void;
}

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
  /** Why nothing can be sent on this page (its model is not available), in plain words. */
  readOnlyReason?: string | null;
  /** Shown under the field: the page's model and preset. */
  footer?: ReactNode;
  /** Show the one-line memory explanation (off while a more specific notice shows). */
  explainFull?: boolean;
  inputRef?: RefObject<HTMLTextAreaElement | null>;
  /** Files picked for this message. */
  files?: Chip[];
  /** A file is too big for the page: sending waits until it is removed. */
  filesBlocked?: boolean;
  /** A plain message about a file that could not be attached. */
  fileProblem?: string | null;
  /** Names of files still being read: sending waits for them. */
  reading?: string[];
  /** The files fit only if older messages are condensed first. */
  willCondense?: boolean;
  /** A file is being dragged over the composer. */
  dropping?: boolean;
  onAttach?: () => void;
  onPastePictures?: (files: File[]) => void;
  onRemoveFile?: (id: number) => void;
  onDismissFileProblem?: () => void;
  /** Picture readiness for this page's model, when a picture chip is present. */
  pictures?: ComposerPictures | null;
  /** The composer's outer element, where dropped files are accepted. */
  zoneRef?: RefObject<HTMLDivElement | null>;
  /** Think before answering, for the next message only. */
  think: boolean;
  onThinkChange: (on: boolean) => void;
  /** The page's model can think; false hides the Think button. */
  canThink: boolean;
  /** Search the web with the configured provider for the next message only. */
  web: boolean;
  onWebChange: (on: boolean) => void;
  /** The page's model can use the web tools; false hides the Web button. */
  canUseWeb: boolean;
  /** Where web searches go, e.g. "DuckDuckGo" or "localhost:8888". */
  webProvider: string;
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

function MicIcon() {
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
      <path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z" />
      <path d="M19 10v2a7 7 0 0 1-14 0v-2" />
      <path d="M12 19v2" />
    </svg>
  );
}

function elapsedText(seconds: number): string {
  const m = Math.floor(seconds / 60);
  const s = seconds % 60;
  return `${String(m)}:${String(s).padStart(2, "0")}`;
}

export function Composer({
  value,
  onChange,
  onSend,
  onStop,
  streaming,
  pending,
  memory,
  blocked: notReady = false,
  readOnlyReason = null,
  footer,
  explainFull = true,
  inputRef,
  files = [],
  filesBlocked = false,
  fileProblem = null,
  reading = [],
  willCondense = false,
  dropping = false,
  onAttach,
  onPastePictures,
  onRemoveFile,
  onDismissFileProblem,
  pictures = null,
  zoneRef,
  think,
  onThinkChange,
  canThink,
  web,
  onWebChange,
  canUseWeb,
  webProvider,
}: ComposerProps) {
  const own = useRef<HTMLTextAreaElement | null>(null);
  const box = inputRef ?? own;
  const blocked = notReady || readOnlyReason !== null;
  // Grow with the text up to a limit, then scroll.
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${String(Math.min(el.scrollHeight, MAX_HEIGHT_PX))}px`;
  }, [value, box]);

  const caretAfterInsert = useRef<number | null>(null);
  const insertDictated = (text: string) => {
    const el = box.current;
    const start = el?.selectionStart ?? value.length;
    const end = el?.selectionEnd ?? start;
    const next = insertAtCaret(value, start, end, text);
    caretAfterInsert.current = next.caret;
    onChange(next.value);
  };
  const dictation = useDictation(insertDictated);
  const speech = useSpeechModel();
  const [voicePrompt, setVoicePrompt] = useState(false);
  const recording = dictation.state === "recording";
  const transcribing = dictation.state === "transcribing";
  const voicePromptOpen = voicePrompt && speech.status?.installed !== true;
  const hasPicture = files.some((f) => f.picture !== null);
  const picturesBlocked = hasPicture && pictures?.status?.state !== "ready";
  const canSend =
    (value.trim() !== "" || hasPicture) &&
    !streaming &&
    !pending &&
    !blocked &&
    !filesBlocked &&
    !picturesBlocked &&
    reading.length === 0;

  // After dictated text lands, put the cursor back in the field after it.
  useEffect(() => {
    const caret = caretAfterInsert.current;
    if (caret === null) return;
    const el = box.current;
    if (!el) return;
    caretAfterInsert.current = null;
    el.focus();
    el.setSelectionRange(caret, caret);
  }, [value, box]);

  // Esc while recording cancels, wherever the focus is.
  const cancelDictation = dictation.cancel;
  useEffect(() => {
    if (!recording) return;
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      cancelDictation();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [recording, cancelDictation]);

  const submit = () => {
    if (!canSend) return;
    onSend(value);
    onChange("");
  };

  const dictate = () => {
    if (transcribing) return;
    if (recording) {
      void dictation.stop();
      return;
    }
    if (speech.status?.installed === true) {
      dictation.start();
    } else {
      setVoicePrompt(true);
    }
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.ctrlKey && e.shiftKey && (e.code === "Space" || e.key === " ")) {
      e.preventDefault();
      dictate();
      return;
    }
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      submit();
    } else if (e.key === "Escape" && recording) {
      e.preventDefault();
      dictation.cancel();
    } else if (e.key === "Escape" && streaming) {
      e.preventDefault();
      onStop();
    }
  };

  const onPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    if (e.clipboardData.getData("text/plain") !== "") return;
    const images = Array.from(e.clipboardData.files).filter((f) => f.type.startsWith("image/"));
    if (images.length === 0) return;
    e.preventDefault();
    onPastePictures?.(images);
  };

  const pictureBlock = (() => {
    if (!hasPicture || pictures === null || pictures.status?.state === "ready") return null;
    const { status, progress, problem } = pictures;
    if (problem !== null) {
      return (
        <>
          <p>{problem}</p>
          <button
            type="button"
            className="text-button text-button--primary"
            onClick={pictures.onDownload}
          >
            Try again
          </button>
        </>
      );
    }
    if (progress !== null) {
      const pct =
        progress.total !== null && progress.total > 0
          ? Math.min(100, Math.round((progress.downloaded / progress.total) * 100))
          : 0;
      return (
        <>
          <p>Downloading the picture add-on� {pct}%</p>
          <button type="button" className="text-button" onClick={pictures.onCancel}>
            Pause
          </button>
        </>
      );
    }
    if (status?.state === "needsAddon") {
      return (
        <>
          <p>
            To see pictures, {status.modelName} needs a {formatBytes(status.addonBytes ?? 0)}{" "}
            add-on.
          </p>
          <button
            type="button"
            className="text-button text-button--primary"
            onClick={pictures.onDownload}
          >
            Download add-on
          </button>
        </>
      );
    }
    if (status?.state === "unable") {
      return <p>{status.message ?? ""}</p>;
    }
    return null;
  })();

  const full = memoryIsFull(memory);
  const voiceModel = speech.status;
  const voiceProgress = speech.progress;
  const speechDownloading =
    voiceProgress !== null ? voiceProgress.state === "running" : (voiceModel?.downloading ?? false);
  const speechPct =
    voiceProgress !== null && voiceProgress.total !== null && voiceProgress.total > 0
      ? Math.min(100, Math.round((voiceProgress.downloaded / voiceProgress.total) * 100))
      : 0;

  const voiceBlock = (() => {
    if (!voicePromptOpen) return null;
    if (speech.error !== null) {
      return (
        <>
          <p>{speech.error}</p>
          <button
            type="button"
            className="text-button text-button--primary"
            onClick={speech.download}
          >
            Try again
          </button>
        </>
      );
    }
    if (speechDownloading) {
      return (
        <>
          <p>Downloading the speech model&hellip; {speechPct}%</p>
          <button type="button" className="text-button" onClick={speech.cancel}>
            Pause
          </button>
        </>
      );
    }
    return (
      <>
        <p>
          To type with your voice, Nart needs a 60 MB speech model. It runs on this computer; your
          voice never leaves it.
        </p>
        <button
          type="button"
          className="text-button text-button--primary"
          onClick={speech.download}
        >
          Download
        </button>
        <button
          type="button"
          className="text-button"
          onClick={() => {
            setVoicePrompt(false);
          }}
        >
          Not now
        </button>
      </>
    );
  })();

  return (
    <div className="composer" ref={zoneRef}>
      {full && explainFull && (
        <p className="composer__warning">
          Memory is getting full. Older messages will be condensed to make room, and nothing is
          deleted.
        </p>
      )}
      {fileProblem !== null && (
        <div className="composer__problem" role="alert">
          <p>{fileProblem}</p>
          <button
            type="button"
            className="icon-button icon-button--small"
            aria-label="Dismiss file message"
            title="Dismiss"
            onClick={onDismissFileProblem}
          >
            <Icon.X size={14} />
          </button>
        </div>
      )}
      {(files.length > 0 || reading.length > 0) && (
        <ul className="composer__files" aria-label="Files for this message">
          {reading.map((name, i) => (
            <li key={`reading-${String(i)}-${name}`} className="chip" data-state="reading">
              <Icon.Paperclip size={14} className="chip__icon" />
              <span className="chip__name">Reading {name}&hellip;</span>
            </li>
          ))}
          {files.map((f) => (
            <li key={f.id} className="chip" data-state={f.tooBig ? "toobig" : "ok"}>
              {f.picture !== null ? (
                <img className="chip__thumb" src={f.picture.thumb} alt="" width={32} height={32} />
              ) : (
                <Icon.Paperclip size={14} className="chip__icon" />
              )}
              <span className="chip__name" title={f.filename}>
                {f.filename}
              </span>
              <span className="chip__note">
                {f.tooBig ? tooBigText(f.tooBig) : `${formatCount(f.tokens)} tokens`}
              </span>
              <button
                type="button"
                className="icon-button icon-button--small"
                aria-label={`Remove ${f.filename}`}
                title="Remove"
                onClick={() => {
                  onRemoveFile?.(f.id);
                }}
              >
                <Icon.X size={14} />
              </button>
            </li>
          ))}
        </ul>
      )}
      {dictation.error !== null && (
        <div className="composer__problem" role="alert">
          <p>{dictation.error}</p>
        </div>
      )}
      {pictureBlock !== null && (
        <div className="composer__pictures" aria-live="polite">
          {pictureBlock}
        </div>
      )}
      {voiceBlock !== null && (
        <div className="composer__pictures" aria-live="polite">
          {voiceBlock}
        </div>
      )}
      {readOnlyReason !== null && <p className="composer__hint">{readOnlyReason}</p>}
      {filesBlocked && <p className="composer__hint">Try a smaller file, or start a new page.</p>}
      {willCondense && !filesBlocked && (
        <p className="composer__hint">Older messages will be condensed to make room.</p>
      )}
      <div
        className="composer__field"
        data-busy={pending || streaming}
        data-drop={dropping ? "true" : undefined}
      >
        <button
          type="button"
          className="icon-button"
          aria-label="Attach a file"
          title="Attach a file"
          disabled={onAttach === undefined || streaming || pending || blocked}
          onClick={onAttach}
        >
          <Icon.Paperclip />
        </button>
        <button
          type="button"
          className="composer__dictate icon-button"
          aria-label="Dictate"
          aria-pressed={recording}
          title={recording ? "Stop" : "Dictate"}
          disabled={transcribing}
          onClick={dictate}
        >
          {transcribing ? (
            <>
              <span className="composer__spinner" aria-hidden="true" />
              <span>Writing it down&hellip;</span>
            </>
          ) : recording ? (
            <>
              <span className="composer__dictate-meter" aria-hidden="true">
                <span style={{ width: `${String(Math.round(dictation.level * 100))}%` }} />
              </span>
              <span className="composer__dictate-time">{elapsedText(dictation.elapsed)}</span>
              <span>Stop</span>
            </>
          ) : (
            <MicIcon />
          )}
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
          onPaste={onPaste}
        />
        {memory && (
          <span className="composer__meta" data-state={full ? "warn" : "ok"}>
            {memoryPercent(memory)}% memory used
          </span>
        )}
        {canThink && (
          <button
            type="button"
            className="composer__think"
            aria-pressed={think}
            title="Think before answering (this message only)"
            disabled={streaming || pending || blocked}
            onClick={() => {
              onThinkChange(!think);
            }}
          >
            Think
          </button>
        )}
        {canUseWeb && (
          <button
            type="button"
            className="composer__web"
            aria-pressed={web}
            title={`Search the web for this message (${webProvider})`}
            disabled={streaming || pending || blocked}
            onClick={() => {
              onWebChange(!web);
            }}
          >
            Web
          </button>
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
      {canUseWeb && web && (
        <p className="composer__web-note">{`This message may search the web with ${webProvider}.`}</p>
      )}
      {footer !== undefined && <div className="composer__foot">{footer}</div>}
    </div>
  );
}
