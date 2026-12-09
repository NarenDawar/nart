import { useCallback, useEffect, useRef, useState } from "react";
import { commands, events, type SetupDownload } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

export interface DownloadState {
  /** The id the download events carry (`hf:<repo>/<file>` for Hugging Face). */
  modelId: string;
  /** What to call it on screen. */
  name: string;
  downloaded: number;
  total: number;
  bytesPerSec: number;
  phase: "running" | "pausing" | "paused" | "error";
  message: string | null;
  /** Started from this screen, so it can be resumed from here. */
  own: boolean;
}

interface Job {
  modelId: string;
  name: string;
  sizeBytes: number;
  /** Starts (or resumes) it. */
  run: () => Promise<unknown>;
}

/**
 * One download at a time, as the app allows. Listens to `setup://download`
 * before anything starts, so no event is missed. `busy` is true while a
 * download runs: other downloads wait.
 */
export function useDownload(
  onFinished: () => void,
  /** The name to show for a download this screen did not start. */
  nameFor: (modelId: string) => string | null = () => null,
) {
  const [state, setState] = useState<DownloadState | null>(null);
  const job = useRef<Job | null>(null);
  const ready = useRef<Promise<void> | null>(null);
  const finished = useRef(onFinished);
  const names = useRef(nameFor);
  useEffect(() => {
    finished.current = onFinished;
    names.current = nameFor;
  });

  useEffect(() => {
    let live = true;
    let unlisten: (() => void) | null = null;
    const onEvent = (p: SetupDownload) => {
      if (!live) return;
      const known = job.current;
      if (p.state === "done") {
        if (known?.modelId === p.modelId) {
          job.current = null;
          setState(null);
        }
        finished.current();
        return;
      }
      setState((cur) => {
        const name =
          cur?.modelId === p.modelId ? cur.name : known?.modelId === p.modelId ? known.name : null;
        if (name === null) {
          // A download started elsewhere (first run): still blocks a second one.
          return {
            modelId: p.modelId,
            name: names.current(p.modelId) ?? p.modelId.replace(/^hf:.*\//, ""),
            downloaded: p.downloaded,
            total: p.total ?? 0,
            bytesPerSec: p.bytesPerSec ?? 0,
            phase: p.state === "running" ? "running" : p.state === "paused" ? "paused" : "error",
            message: p.message,
            own: false,
          };
        }
        const phase =
          p.state === "running"
            ? cur?.phase === "pausing"
              ? "pausing"
              : "running"
            : p.state === "paused"
              ? "paused"
              : "error";
        return {
          modelId: p.modelId,
          name,
          downloaded: p.downloaded,
          total: p.total ?? cur?.total ?? 0,
          bytesPerSec: p.bytesPerSec ?? 0,
          phase,
          message: p.state === "error" ? (p.message ?? "The download stopped. Try again.") : null,
          own: true,
        };
      });
    };
    ready.current = events.setupDownload
      .listen((e) => {
        onEvent(e.payload);
      })
      .then((u) => {
        if (live) unlisten = u;
        else u();
      });
    return () => {
      live = false;
      unlisten?.();
    };
  }, []);

  const begin = useCallback(async (j: Job) => {
    job.current = j;
    setState({
      modelId: j.modelId,
      name: j.name,
      downloaded: 0,
      total: j.sizeBytes,
      bytesPerSec: 0,
      phase: "running",
      message: null,
      own: true,
    });
    try {
      await ready.current;
      await j.run();
    } catch (e) {
      setState((cur) =>
        cur?.modelId === j.modelId ? { ...cur, phase: "error", message: errorText(e) } : cur,
      );
    }
  }, []);

  const resume = useCallback(() => {
    const j = job.current;
    if (j) void begin(j);
  }, [begin]);

  const pause = useCallback(() => {
    setState((cur) => (cur ? { ...cur, phase: "pausing" } : cur));
    commands.cancelModelDownload().catch(() => undefined);
  }, []);

  /** Throws the unfinished file away. */
  const discard = useCallback(async () => {
    const id = state?.modelId;
    if (id === undefined) return;
    try {
      await commands.discardPartialDownload(id);
      job.current = null;
      setState(null);
    } catch (e) {
      setState((cur) => (cur ? { ...cur, message: errorText(e) } : cur));
    }
  }, [state?.modelId]);

  const busy = state !== null && (state.phase === "running" || state.phase === "pausing");
  return { state, busy, begin, resume, pause, discard };
}
