import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import {
  commands,
  events,
  type ChatStream,
  type AttachmentRef,
  type ConversationId,
  type Message,
  type MessageId,
  type ProjectId,
  type SendResult,
  type SiblingInfo,
  type SourceRef,
  type SwitchMarker,
  type Thread,
  type ToolUse,
} from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

/* ------------------------------------------------------------------------ */
/* Stream store: one listener for the whole app                               */
/* ------------------------------------------------------------------------ */

/** A connection tool waiting for the person to allow or deny it. */
export type ToolAsk = {
  callId: string;
  server: string;
  tool: string;
  arguments: string;
};

function parseToolAsk(text: string | null): ToolAsk | null {
  try {
    const raw: unknown = JSON.parse(text ?? "");
    if (typeof raw === "object" && raw !== null) {
      const o = raw as Record<string, unknown>;
      if (
        typeof o.callId === "string" &&
        typeof o.server === "string" &&
        typeof o.tool === "string" &&
        typeof o.arguments === "string"
      ) {
        return { callId: o.callId, server: o.server, tool: o.tool, arguments: o.arguments };
      }
    }
  } catch {
    // A bad payload is ignored.
  }
  return null;
}

/** What the app has heard so far about one reply being written. */
interface LiveReply {
  text: string;
  /** The model's thinking so far, shown above the reply. */
  thinking: string;
  /** When the first thinking event arrived, in ms from `Date.now()`. */
  thoughtStart: number | null;
  /** When the first answer token arrived, in ms from `Date.now()`. */
  thoughtEnd: number | null;
  end: "done" | "stopped" | "error" | null;
  error: string | null;
  warning: string | null;
  /** The engine stopped the reply at its length limit. */
  lengthLimited: boolean;
  /** Tools used so far, in order. */
  tools: ToolUse[];
  /** A connection tool waiting for an answer, or null. */
  ask: ToolAsk | null;
}

type StreamListener = (ev: ChatStream) => void;

const nextFrame: (cb: () => void) => void =
  typeof requestAnimationFrame === "function"
    ? (cb) => requestAnimationFrame(cb)
    : (cb) => setTimeout(cb, 16);

/**
 * Records every `chat://stream` event by reply id, whether or not a view
 * knows that id yet. A send's ids are unknown until its command returns,
 * and the first notices and tokens can arrive before that, so they are kept
 * here and read back once the result is in. Views re-render at most once a
 * frame while tokens stream.
 */
export class StreamStore {
  private live = new Map<MessageId, LiveReply>();
  private listeners = new Set<StreamListener>();
  private watchers = new Set<() => void>();
  private snapshot: ReadonlyMap<MessageId, Readonly<LiveReply>> = new Map();
  private framePending = false;
  private ready: Promise<void> | null = null;

  /**
   * Resolves once the app is subscribed. Call before any send. A failed
   * subscription is not kept: the next call tries again.
   */
  start(): Promise<void> {
    this.ready ??= events.chatStream
      .listen((e) => {
        this.receive(e.payload);
      })
      .then(
        () => undefined,
        (e: unknown) => {
          this.ready = null;
          throw e;
        },
      );
    return this.ready;
  }

  receive(ev: ChatStream): void {
    const id = ev.assistantMessageId;
    // A title (or condensed note) is not part of the reply text, and it can
    // arrive after the finished reply was forgotten; it must not bring the
    // reply back as "still being written".
    if (ev.kind === "title" || ev.kind === "condensed") {
      for (const fn of this.listeners) fn(ev);
      return;
    }
    const l = this.live.get(id) ?? {
      text: "",
      thinking: "",
      thoughtStart: null,
      thoughtEnd: null,
      end: null,
      error: null,
      warning: null,
      lengthLimited: false,
      tools: [],
      ask: null,
    };
    switch (ev.kind) {
      case "token":
        l.text += ev.text ?? "";
        if (l.thoughtStart !== null) l.thoughtEnd ??= Date.now();
        break;
      case "thinking":
        l.thinking += ev.text ?? "";
        l.thoughtStart ??= Date.now();
        break;
      case "done":
        l.ask = null;
        l.end = "done";
        l.lengthLimited = ev.lengthLimited;
        break;
      case "stopped":
        l.ask = null;
        l.end = "stopped";
        break;
      case "error":
        l.ask = null;
        l.end = "error";
        l.error = ev.text;
        break;
      case "warning":
        l.warning = ev.text;
        break;
      case "tool":
        l.ask = null;
        try {
          l.tools.push(JSON.parse(ev.text ?? "") as ToolUse);
        } catch {
          // A bad payload is ignored.
        }
        break;
      case "toolask": {
        const ask = parseToolAsk(ev.text);
        if (ask !== null) l.ask = ask;
        break;
      }
    }
    this.live.set(id, l);
    for (const fn of this.listeners) fn(ev);
    if (ev.kind === "token" || ev.kind === "thinking") this.changedSoon();
    else this.changed();
  }

  get(id: MessageId): LiveReply | undefined {
    return this.live.get(id);
  }

  forget(id: MessageId): void {
    if (this.live.delete(id)) this.changed();
  }

  listen(fn: StreamListener): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  subscribe = (fn: () => void): (() => void) => {
    this.watchers.add(fn);
    return () => this.watchers.delete(fn);
  };

  /** An unchanging copy of what is known, replaced on every change (for rendering). */
  getSnapshot = (): ReadonlyMap<MessageId, Readonly<LiveReply>> => this.snapshot;

  private changed(): void {
    this.snapshot = new Map([...this.live].map(([id, l]) => [id, { ...l }]));
    for (const fn of this.watchers) fn();
  }

  private changedSoon(): void {
    if (this.framePending) return;
    this.framePending = true;
    nextFrame(() => {
      this.framePending = false;
      this.changed();
    });
  }
}

let store = new StreamStore();

/** Tests only: forget every stream and the subscription. */
export function resetStreamStore(): void {
  store = new StreamStore();
}

/* ------------------------------------------------------------------------ */
/* The hook                                                                   */
/* ------------------------------------------------------------------------ */

/** A message as the view shows it: saved text, or the live text while it streams. */
export interface ChatMessage {
  message: Message;
  siblings: SiblingInfo;
  /** Files sent with this (user) message. */
  attachments: AttachmentRef[];
  /** Folder excerpts sent with this (user) message, where they came from. */
  sources: SourceRef[];
  /** Set when this row is a note that the model was switched here. */
  marker: SwitchMarker | null;
  /** This reply rewrote the page's canvas; show a short line instead of its text. */
  canvas: boolean;
  /** The plain error a failed reply came with, when the app heard it. */
  errorText: string | null;
  /** The reply was stopped at its length limit (known for replies written this session). */
  lengthLimited?: boolean;
  /** A connection tool waiting for an answer, on a reply being written. */
  ask?: ToolAsk | null;
}

export interface ChatView {
  conversationId: ConversationId;
  title: string;
  leafId: MessageId | null;
  messages: ChatMessage[];
  condensations: Thread["condensations"];
  memory: Thread["memory"];
}

export interface ChatStreamApi {
  /** `null` for a new page that has no messages yet. */
  thread: ChatView | null;
  loading: boolean;
  loadError: string | null;
  /** The reply being written on this page (Stop applies to it). */
  streaming: MessageId | null;
  /** A send is saved but its result is not back yet; condensing may be running. */
  pending: boolean;
  error: string | null;
  notice: string | null;
  /** A fact the model suggested saving about the person, for the page's reply. */
  aboutSuggestion: string | null;
  dismissError: () => void;
  dismissNotice: () => void;
  clearAboutSuggestion: () => void;
  /** `files` are the files picked for this message (already read by `attachFile`). `think` asks the model to think first, for this message only; `web` allows web search for this message only. */
  send: (text: string, files?: SentFile[], think?: boolean, web?: boolean) => Promise<boolean>;
  stop: () => void;
  regenerate: (assistantId: MessageId) => Promise<boolean>;
  edit: (userId: MessageId, text: string) => Promise<boolean>;
  switchBranch: (messageId: MessageId) => Promise<void>;
  reload: () => void;
  /** Reads the page again without the loading state (after a model or preset switch). */
  refresh: () => void;
}

/** A file picked for a message: its id (to send) and what to show meanwhile. */
export interface SentFile {
  id: number;
  filename: string;
  byteSize: number;
  picture?: { width: number; height: number } | null;
}

interface Options {
  /** A first send created this page. */
  onCreated?: (id: ConversationId) => void;
  /** The page's title or order in the list may have changed. */
  onChanged?: () => void;
  /** The project a page created by the first send goes in. */
  projectId?: ProjectId | null;
}

const TEMP_USER = -1;
const TEMP_REPLY = -2;

function tempMessage(
  id: MessageId,
  conversationId: ConversationId,
  parentId: MessageId | null,
  role: "user" | "assistant",
  content: string,
): Message {
  return {
    id,
    conversationId,
    parentId,
    role,
    content,
    status: role === "user" ? "complete" : "streaming",
    modelId: null,
    tokenCount: null,
    createdAt: Date.now(),
    reasoning: null,
    thoughtMs: null,
    toolUses: [],
  };
}

function only(id: MessageId): SiblingInfo {
  return { index: 0, count: 1, ids: [id] };
}

/** One more sibling at the end, standing in until the reload brings real ids. */
function plusOne(s: SiblingInfo, id: MessageId): SiblingInfo {
  return { index: s.count, count: s.count + 1, ids: [...s.ids, id] };
}

function emptyThread(conversationId: ConversationId): Thread {
  return {
    conversationId,
    title: "",
    leafId: null,
    messages: [],
    condensations: [],
    memory: null,
  };
}

/** Swaps the stand-in ids for the ones the command returned. */
function withRealIds(t: Thread, r: SendResult): Thread {
  const swap = (id: MessageId) =>
    id === TEMP_USER ? r.userMessageId : id === TEMP_REPLY ? r.assistantMessageId : id;
  return {
    ...t,
    conversationId: r.conversationId,
    leafId: r.assistantMessageId,
    messages: t.messages.map(({ message, siblings, attachments, sources, canvas, marker }) => ({
      marker,
      attachments,
      sources,
      canvas,
      message: {
        ...message,
        id: swap(message.id),
        parentId: message.parentId === null ? null : swap(message.parentId),
        conversationId: r.conversationId,
      },
      siblings: { ...siblings, ids: siblings.ids.map(swap) },
    })),
  };
}

/**
 * Loads one page and keeps it current while replies stream in.
 *
 * Every send waits for the stream subscription first; events that arrive
 * before the command's result are held in the store and applied once the ids
 * are known. Events for messages not on the displayed branch are ignored
 * (switching branches mid-reply is allowed); the page reloads when its reply
 * ends.
 */
export function useChatStream(
  conversationId: ConversationId | null,
  { onCreated, onChanged, projectId }: Options = {},
): ChatStreamApi {
  const [thread, setThread] = useState<Thread | null>(null);
  const [loading, setLoading] = useState(conversationId !== null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [streaming, setStreaming] = useState<MessageId | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [aboutSuggestion, setAboutSuggestion] = useState<string | null>(null);
  const live = useSyncExternalStore(store.subscribe, store.getSnapshot);
  /** The page this state belongs to, and the page our own first send created. */
  const [shownId, setShownId] = useState(conversationId);
  const [createdId, setCreatedId] = useState<ConversationId | null>(null);

  // Another page: reset during render, so nothing from the old page shows.
  if (shownId !== conversationId) {
    setShownId(conversationId);
    // Only the step from a blank page to the page its first send created
    // keeps state; any later visit to that page starts clean.
    const own = shownId === null && conversationId !== null && conversationId === createdId;
    if (createdId !== null) setCreatedId(null);
    if (!own) {
      setThread(null);
      setStreaming(null);
      setPending(false);
      setError(null);
      setNotice(null);
      setAboutSuggestion(null);
      setLoadError(null);
      setLoading(conversationId !== null);
    }
  }

  const threadRef = useRef(thread);
  const streamingRef = useRef(streaming);
  const busyRef = useRef(false);
  const convRef = useRef(conversationId);
  /** Set when this hook's own send created the page, so the prop change keeps state. */
  const createdRef = useRef<ConversationId | null>(null);
  /** Bumped on every page change; late results for an old page are dropped. */
  const genRef = useRef(0);
  const loadSeq = useRef(0);
  const callbacks = useRef({ onCreated, onChanged });
  /** The project the next new page goes in (only the first send reads it). */
  const projectRef = useRef<ProjectId | null>(projectId ?? null);
  useLayoutEffect(() => {
    threadRef.current = thread;
    streamingRef.current = streaming;
    busyRef.current = pending || streaming !== null;
    callbacks.current = { onCreated, onChanged };
    projectRef.current = projectId ?? null;
  });

  const refresh = useCallback(async () => {
    const c = convRef.current;
    if (c === null) return;
    const seq = ++loadSeq.current;
    const gen = genRef.current;
    try {
      const t = await commands.getThread(c, null);
      if (seq !== loadSeq.current || gen !== genRef.current) return;
      setThread(t);
      setLoadError(null);
      // A saved reply still marked streaming is being written right now
      // (startup turns leftovers into "interrupted").
      const last = t.messages.at(-1)?.message;
      if (last?.role === "assistant" && last.status === "streaming") {
        if (!store.get(last.id)?.end) {
          streamingRef.current = last.id;
          setStreaming(last.id);
        }
      }
      // Finished replies are now saved in full; errors and the length-limit
      // note stay for their message.
      for (const { message } of t.messages) {
        const heard = store.get(message.id);
        if (
          heard &&
          heard.end !== null &&
          heard.end !== "error" &&
          !heard.lengthLimited &&
          message.status !== "streaming"
        ) {
          store.forget(message.id);
        }
      }
    } catch (e) {
      if (seq !== loadSeq.current || gen !== genRef.current) return;
      setLoadError(errorText(e));
    } finally {
      if (seq === loadSeq.current && gen === genRef.current) setLoading(false);
    }
  }, []);

  // Page changes: load the new page (its state was reset during render).
  const prevIdRef = useRef(conversationId);
  useEffect(() => {
    const prev = prevIdRef.current;
    prevIdRef.current = conversationId;
    convRef.current = conversationId;
    const own = prev === null && conversationId !== null && conversationId === createdRef.current;
    createdRef.current = null;
    if (own) return; // our own first send made this page: keep the streaming state
    genRef.current++;
    if (conversationId !== null) void refresh();
  }, [conversationId, refresh]);

  // Subscribe as soon as the view mounts, so the first send is not delayed.
  useEffect(() => {
    store.start().catch(() => undefined);
  }, []);

  // Stream events that concern this page.
  useEffect(
    () =>
      store.listen((ev) => {
        const id = ev.assistantMessageId;
        const t = threadRef.current;
        const shown = t?.messages.some((m) => m.message.id === id) ?? false;
        const mine = shown || id === streamingRef.current;
        if (!mine) return;
        switch (ev.kind) {
          case "title":
            if (ev.text) {
              const title = ev.text;
              setThread((cur) => (cur ? { ...cur, title } : cur));
            }
            callbacks.current.onChanged?.();
            break;
          case "warning":
            if (ev.text) setNotice(ev.text);
            break;
          case "about":
            if (ev.text) setAboutSuggestion(ev.text);
            break;
          case "done":
          case "stopped":
          case "error":
            if (id === streamingRef.current) setStreaming(null);
            void refresh();
            callbacks.current.onChanged?.();
            break;
          case "token":
          case "thinking":
          case "condensed":
          case "tool":
          case "toolask":
            break;
        }
      }),
    [refresh],
  );

  /** Runs one send-like command with stand-ins shown until its result is back. */
  const run = useCallback(
    async (optimistic: Thread, call: () => Promise<SendResult>): Promise<boolean> => {
      if (streamingRef.current !== null) return false;
      const before = threadRef.current;
      const gen = genRef.current;
      const startConv = convRef.current;
      busyRef.current = true; // before the next render, against a double Enter
      setError(null);
      setNotice(null);
      setPending(true);
      setThread(optimistic);
      try {
        await store.start();
        const r = await call();
        if (gen !== genRef.current) {
          // The user moved to another page meanwhile; the reply still
          // streams and is saved there.
          callbacks.current.onChanged?.();
          return true;
        }
        if (startConv === null) {
          createdRef.current = r.conversationId;
          convRef.current = r.conversationId;
          setCreatedId(r.conversationId);
          callbacks.current.onCreated?.(r.conversationId);
        }
        setThread((cur) => (cur ? withRealIds(cur, r) : cur));
        const heard = store.get(r.assistantMessageId);
        if (heard?.warning) setNotice(heard.warning);
        if (!heard?.end) {
          streamingRef.current = r.assistantMessageId;
          setStreaming(r.assistantMessageId);
        }
        void refresh();
        callbacks.current.onChanged?.();
        return true;
      } catch (e) {
        if (gen === genRef.current) {
          setThread(before);
          setError(errorText(e));
        }
        return false;
      } finally {
        if (gen === genRef.current) setPending(false);
      }
    },
    [refresh],
  );

  const send = useCallback(
    (text: string, files: SentFile[] = [], think = false, web?: boolean) => {
      const hasPicture = files.some((f) => f.picture !== undefined && f.picture !== null);
      if (busyRef.current || (text.trim() === "" && !hasPicture)) return Promise.resolve(false);
      const c = convRef.current;
      // An existing page that has not loaded (or failed to): sending now
      // would start a second first message and fork the page.
      if (c !== null && threadRef.current === null) return Promise.resolve(false);
      const base = threadRef.current ?? emptyThread(c ?? 0);
      const parent = base.leafId;
      const optimistic: Thread = {
        ...base,
        leafId: TEMP_REPLY,
        messages: [
          ...base.messages,
          {
            message: tempMessage(TEMP_USER, base.conversationId, parent, "user", text),
            siblings: only(TEMP_USER),
            attachments: files.map((f) => ({
              id: f.id,
              filename: f.filename,
              byteSize: f.byteSize,
              picture:
                f.picture === undefined || f.picture === null
                  ? null
                  : { width: f.picture.width, height: f.picture.height },
            })),
            sources: [],
            canvas: false,
            marker: null,
          },
          {
            message: tempMessage(TEMP_REPLY, base.conversationId, TEMP_USER, "assistant", ""),
            siblings: only(TEMP_REPLY),
            attachments: [],
            sources: [],
            canvas: false,
            marker: null,
          },
        ],
      };
      return run(optimistic, () =>
        commands.sendMessage(
          c,
          parent,
          text,
          files.map((f) => f.id),
          think,
          web ?? false,
          c === null ? (projectRef.current ?? null) : null,
        ),
      );
    },
    [run],
  );

  const regenerate = useCallback(
    (assistantId: MessageId) => {
      const t = threadRef.current;
      const i = t?.messages.findIndex((m) => m.message.id === assistantId) ?? -1;
      const target = t?.messages[i];
      if (!t || !target || busyRef.current) return Promise.resolve(false);
      const optimistic: Thread = {
        ...t,
        leafId: TEMP_REPLY,
        messages: [
          ...t.messages.slice(0, i),
          {
            message: tempMessage(
              TEMP_REPLY,
              t.conversationId,
              target.message.parentId,
              "assistant",
              "",
            ),
            siblings: plusOne(target.siblings, TEMP_REPLY),
            attachments: [],
            sources: [],
            canvas: false,
            marker: null,
          },
        ],
      };
      return run(optimistic, () => commands.regenerate(assistantId));
    },
    [run],
  );

  const edit = useCallback(
    (userId: MessageId, text: string) => {
      const t = threadRef.current;
      const i = t?.messages.findIndex((m) => m.message.id === userId) ?? -1;
      const target = t?.messages[i];
      if (!t || !target || busyRef.current || text.trim() === "") return Promise.resolve(false);
      const optimistic: Thread = {
        ...t,
        leafId: TEMP_REPLY,
        messages: [
          ...t.messages.slice(0, i),
          {
            message: tempMessage(
              TEMP_USER,
              t.conversationId,
              target.message.parentId,
              "user",
              text,
            ),
            siblings: plusOne(target.siblings, TEMP_USER),
            attachments: target.attachments,
            sources: [],
            canvas: false,
            marker: null,
          },
          {
            message: tempMessage(TEMP_REPLY, t.conversationId, TEMP_USER, "assistant", ""),
            siblings: only(TEMP_REPLY),
            attachments: [],
            sources: [],
            canvas: false,
            marker: null,
          },
        ],
      };
      // No file list: the edit keeps the files the message had.
      return run(optimistic, () => commands.editMessage(userId, text, null));
    },
    [run],
  );

  const stop = useCallback(() => {
    const id = streamingRef.current;
    if (id !== null) {
      commands.stopGeneration(id).catch((e: unknown) => {
        setError(errorText(e));
      });
    }
  }, []);

  const switchBranch = useCallback(async (messageId: MessageId) => {
    const gen = genRef.current;
    try {
      const t = await commands.switchBranch(messageId);
      if (gen === genRef.current) setThread(t);
    } catch (e) {
      if (gen === genRef.current) setError(errorText(e));
    }
  }, []);

  const view = useMemo<ChatView | null>(() => {
    if (!thread) return null;
    return {
      conversationId: thread.conversationId,
      title: thread.title,
      leafId: thread.leafId,
      condensations: thread.condensations,
      memory: thread.memory,
      messages: thread.messages.map(
        ({ message, siblings, attachments, sources, canvas, marker }) => {
          const l = message.role === "assistant" ? live.get(message.id) : undefined;
          if (!l)
            return { message, siblings, attachments, sources, canvas, marker, errorText: null };
          if (l.end === null) {
            // The live text holds every token since the send; the saved text is a prefix.
            const content = l.text.length >= message.content.length ? l.text : message.content;
            const reasoning =
              l.thinking.length > (message.reasoning ?? "").length ? l.thinking : message.reasoning;
            const thoughtMs =
              l.thoughtStart !== null && l.thoughtEnd !== null
                ? l.thoughtEnd - l.thoughtStart
                : message.thoughtMs;
            const toolUses = l.tools.length > message.toolUses.length ? l.tools : message.toolUses;
            return {
              message: { ...message, content, status: "streaming", reasoning, thoughtMs, toolUses },
              siblings,
              attachments,
              sources,
              canvas,
              marker,
              errorText: null,
              ask: l.ask,
            };
          }
          return {
            message,
            siblings,
            attachments,
            sources,
            canvas,
            marker,
            errorText: l.error,
            lengthLimited: l.lengthLimited,
          };
        },
      ),
    };
  }, [thread, live]);

  return {
    thread: view,
    loading,
    loadError,
    streaming,
    pending,
    error,
    notice,
    aboutSuggestion,
    dismissError: useCallback(() => {
      setError(null);
    }, []),
    dismissNotice: useCallback(() => {
      setNotice(null);
    }, []),
    clearAboutSuggestion: useCallback(() => {
      setAboutSuggestion(null);
    }, []),
    send,
    stop,
    regenerate,
    edit,
    switchBranch,
    reload: useCallback(() => {
      setLoading(true);
      void refresh();
    }, [refresh]),
    refresh: useCallback(() => {
      void refresh();
    }, [refresh]),
  };
}
