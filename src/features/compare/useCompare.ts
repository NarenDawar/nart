import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import {
  commands,
  events,
  type CompareId,
  type CompareStream,
  type CompareView,
  type ConversationId,
  type Side,
  type SideStatus,
  type Verdict,
} from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

/* ------------------------------------------------------------------------ */
/* Stream store: one listener for the whole app                               */
/* ------------------------------------------------------------------------ */

/** Where a side is in the run being watched. */
export type LivePhase = "waiting" | "loading" | "writing" | "done" | "failed";

interface LiveSide {
  phase: LivePhase;
  text: string;
  reason: string | null;
}

interface LiveRun {
  /** The sides this run writes, in order. */
  sides: Side[];
  a: LiveSide | null;
  b: LiveSide | null;
  ended: boolean;
}

export interface CompareSnapshot {
  runs: ReadonlyMap<CompareId, Readonly<LiveRun>>;
  /** The comparison running now. Only one runs at a time. */
  active: CompareId | null;
  /** A start was sent and its id has not come back yet. */
  starting: boolean;
}

const waiting = (): LiveSide => ({ phase: "waiting", text: "", reason: null });

const nextFrame: (cb: () => void) => void =
  typeof requestAnimationFrame === "function"
    ? (cb) => requestAnimationFrame(cb)
    : (cb) => setTimeout(cb, 16);

/**
 * Records every `compare://stream` event by comparison id. A start's id is
 * unknown until its command returns, and the first tokens can arrive before
 * that; only one comparison runs at a time, so they are kept here and read
 * back once the id is in. Views re-render at most once a frame while tokens
 * stream. It outlives the view, so leaving Compare mid-run loses nothing.
 */
export class CompareStore {
  private runs = new Map<CompareId, LiveRun>();
  private active: CompareId | null = null;
  private starting = false;
  private listeners = new Set<(ev: CompareStream) => void>();
  private watchers = new Set<() => void>();
  private snapshot: CompareSnapshot = { runs: new Map(), active: null, starting: false };
  private framePending = false;
  private ready: Promise<void> | null = null;

  /** Resolves once subscribed. A failed subscription is tried again next time. */
  start(): Promise<void> {
    this.ready ??= events.compareStream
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

  receive(ev: CompareStream): void {
    let run = this.runs.get(ev.session);
    if (!run) {
      run = { sides: ["a", "b"], a: waiting(), b: waiting(), ended: false };
      this.runs.set(ev.session, run);
      if (this.starting) this.active = ev.session;
    }
    const side = run[ev.side] ?? waiting();
    run[ev.side] = side;
    switch (ev.kind) {
      case "loading":
        side.phase = "loading";
        break;
      case "token":
        if (side.phase !== "writing") {
          side.phase = "writing";
          side.text = "";
        }
        side.text += ev.text ?? "";
        break;
      case "done":
        side.phase = "done";
        if (run.sides.every((s) => run[s]?.phase === "done")) this.end(ev.session, run);
        break;
      case "error":
        side.phase = "failed";
        side.reason = ev.text;
        // A run stops at its first failure or stop.
        this.end(ev.session, run);
        break;
    }
    for (const fn of this.listeners) fn(ev);
    if (ev.kind === "token") this.changedSoon();
    else this.changed();
  }

  private end(id: CompareId, run: LiveRun): void {
    run.ended = true;
    if (this.active === id) this.active = null;
  }

  /** Before `start_compare` is sent. */
  beginStart(): void {
    this.starting = true;
    this.changed();
  }

  /** `start_compare` returned `id`. Events may already have come in. */
  started(id: CompareId): void {
    this.starting = false;
    const run = this.runs.get(id);
    if (!run) {
      this.runs.set(id, { sides: ["a", "b"], a: waiting(), b: waiting(), ended: false });
      this.active = id;
    } else if (!run.ended) {
      this.active = id;
    }
    this.changed();
  }

  startFailed(): void {
    this.starting = false;
    this.changed();
  }

  /**
   * Before `retry_compare` is sent for `sides`. Returns an undo for a
   * refused retry, which puts back what was known before.
   */
  beginRetry(id: CompareId, sides: Side[]): () => void {
    const before = this.runs.get(id);
    const run: LiveRun = {
      sides,
      a: sides.includes("a") ? waiting() : (before?.a ?? null),
      b: sides.includes("b") ? waiting() : (before?.b ?? null),
      ended: false,
    };
    this.runs.set(id, run);
    this.active = id;
    this.changed();
    return () => {
      if (this.runs.get(id) !== run) return;
      if (before) this.runs.set(id, before);
      else this.runs.delete(id);
      if (this.active === id) this.active = null;
      this.changed();
    };
  }

  forget(id: CompareId): void {
    if (this.runs.delete(id)) this.changed();
  }

  listen(fn: (ev: CompareStream) => void): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  subscribe = (fn: () => void): (() => void) => {
    this.watchers.add(fn);
    return () => this.watchers.delete(fn);
  };

  getSnapshot = (): CompareSnapshot => this.snapshot;

  private changed(): void {
    this.snapshot = {
      runs: new Map(
        [...this.runs].map(([id, r]) => [id, { ...r, a: r.a && { ...r.a }, b: r.b && { ...r.b } }]),
      ),
      active: this.active,
      starting: this.starting,
    };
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

let store = new CompareStore();

export function compareStore(): CompareStore {
  return store;
}

/** Tests only: forget every run and the subscription. */
export function resetCompareStore(): void {
  store = new CompareStore();
}

/** What the store knows, re-read on every change. */
export function useCompareSnapshot(): CompareSnapshot {
  const s = store;
  useEffect(() => {
    void s.start().catch(() => undefined);
  }, [s]);
  return useSyncExternalStore(s.subscribe, s.getSnapshot);
}

/* ------------------------------------------------------------------------ */
/* The hook                                                                   */
/* ------------------------------------------------------------------------ */

/** How a pane shows its side. `idle`: not written and nothing runs. */
export type AnswerState = LivePhase | "idle";

export interface Answer {
  text: string;
  state: AnswerState;
  /** For `failed`: the plain reason, when one is known. */
  reason: string | null;
}

/** Shown for a side that failed earlier, when its reason was not seen here. */
export const MSG_NOT_FINISHED = "This answer was not finished.";

function savedOf(view: CompareView | null, side: Side): { text: string; status: SideStatus } {
  if (view === null) return { text: "", status: "pending" };
  return side === "a"
    ? { text: view.answerA, status: view.statusA }
    : { text: view.answerB, status: view.statusB };
}

function answerOf(
  view: CompareView | null,
  run: Readonly<LiveRun> | undefined,
  running: boolean,
  side: Side,
): Answer {
  const saved = savedOf(view, side);
  const live = run?.[side] ?? null;
  if (running && live) {
    const text =
      live.phase === "writing" || live.phase === "done"
        ? live.text
        : live.phase === "failed"
          ? live.text || saved.text
          : "";
    return { text, state: live.phase, reason: live.reason };
  }
  const text = live && live.text !== "" ? live.text : saved.text;
  if (live?.phase === "failed") return { text, state: "failed", reason: live.reason };
  if (live?.phase === "done" || saved.status === "done")
    return { text, state: "done", reason: null };
  if (saved.status === "failed") return { text, state: "failed", reason: MSG_NOT_FINISHED };
  return { text, state: running ? "waiting" : "idle", reason: null };
}

/**
 * One comparison: its saved state, the answers as they stream, and the
 * actions on it. `getCompare` is the truth once a run settles, so it is read
 * again after every `done` and `error`.
 */
export function useCompare(id: CompareId | null) {
  const snap = useCompareSnapshot();
  const [view, setView] = useState<CompareView | null>(null);
  const [shownId, setShownId] = useState(id);
  const [problem, setProblem] = useState<string | null>(null);
  const [voting, setVoting] = useState(false);
  const current = useRef(id);

  if (shownId !== id) {
    setShownId(id);
    setView(null);
    setProblem(null);
  }

  useEffect(() => {
    current.current = id;
  }, [id]);

  const refresh = useCallback(() => {
    if (id === null) return;
    commands.getCompare(id).then(
      (v) => {
        if (current.current === id) setView(v);
      },
      (e: unknown) => {
        if (current.current === id) setProblem(errorText(e));
      },
    );
  }, [id]);

  useEffect(refresh, [refresh]);

  useEffect(() => {
    if (id === null) return;
    return store.listen((ev) => {
      if (ev.session === id && (ev.kind === "done" || ev.kind === "error")) refresh();
    });
  }, [id, refresh]);

  const run = id === null ? undefined : snap.runs.get(id);
  const running = id !== null && snap.active === id;
  const a = answerOf(view, run, running, "a");
  const b = answerOf(view, run, running, "b");
  const loading: Side | null = running
    ? a.state === "loading"
      ? "a"
      : b.state === "loading"
        ? "b"
        : null
    : null;
  const failed = a.state === "failed" || b.state === "failed";
  const canVote = view !== null && view.canVote && !running && !failed && view.reveal === null;

  const vote = useCallback(
    async (verdict: Verdict) => {
      if (id === null || voting) return;
      setVoting(true);
      setProblem(null);
      try {
        const reveal = await commands.voteCompare(id, verdict);
        if (current.current === id)
          setView((v) => (v === null ? v : { ...v, reveal, canVote: false }));
      } catch (e) {
        if (current.current === id) setProblem(errorText(e));
      } finally {
        setVoting(false);
      }
    },
    [id, voting],
  );

  const retry = useCallback(async () => {
    if (id === null || view === null || snap.active !== null || snap.starting) return;
    const sides = (["a", "b"] as const).filter((s) => savedOf(view, s).status !== "done");
    if (sides.length === 0) return;
    setProblem(null);
    const undo = store.beginRetry(id, sides);
    try {
      await commands.retryCompare(id);
    } catch (e) {
      undo();
      if (current.current === id) setProblem(errorText(e));
      refresh();
    }
  }, [id, view, snap.active, snap.starting, refresh]);

  const stop = useCallback(async () => {
    if (id === null) return;
    try {
      await commands.stopCompare(id);
    } catch (e) {
      if (current.current === id) setProblem(errorText(e));
    }
  }, [id]);

  const keepChatting = useCallback(
    async (side: Side): Promise<ConversationId | null> => {
      if (id === null) return null;
      setProblem(null);
      try {
        return await commands.keepChatting(id, side);
      } catch (e) {
        if (current.current === id) setProblem(errorText(e));
        return null;
      }
    },
    [id],
  );

  return {
    view,
    answers: { a, b },
    loading,
    running,
    /** Another comparison runs (or is starting): this one can't be retried now. */
    busy: snap.active !== null || snap.starting,
    canVote,
    voting,
    problem,
    vote,
    retry,
    stop,
    keepChatting,
  };
}

export type CompareApi = ReturnType<typeof useCompare>;
