import { useCallback, useEffect, useRef, useState } from "react";
import { commands, events, type VoiceLevel } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

export type DictationState = "idle" | "recording" | "transcribing";

export interface DictationApi {
  state: DictationState;
  level: number;
  elapsed: number;
  error: string | null;
  start: () => void;
  stop: () => Promise<string | null>;
  cancel: () => void;
}

function attempt<T>(run: () => Promise<T>): Promise<T> {
  try {
    return Promise.resolve(run());
  } catch (e) {
    return Promise.reject(e instanceof Error ? e : new Error(String(e)));
  }
}

/** Record, stop and transcribe with the Rust dictation commands, followed by `voiceLevel` events. */
export function useDictation(onText?: (text: string) => void): DictationApi {
  const [state, setState] = useState<DictationState>("idle");
  const [level, setLevel] = useState(0);
  const [elapsed, setElapsed] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const stateRef = useRef<DictationState>("idle");
  const mounted = useRef(true);
  const timer = useRef<ReturnType<typeof setInterval> | null>(null);
  const onTextRef = useRef(onText);

  useEffect(() => {
    onTextRef.current = onText;
  });

  const change = useCallback((next: DictationState) => {
    stateRef.current = next;
    setState(next);
  }, []);

  const clearTimer = useCallback(() => {
    if (timer.current !== null) {
      clearInterval(timer.current);
      timer.current = null;
    }
  }, []);

  const cancel = useCallback(() => {
    if (stateRef.current !== "recording") return;
    clearTimer();
    change("idle");
    setLevel(0);
    setElapsed(0);
    attempt(() => commands.cancelDictation()).catch((e: unknown) => {
      if (mounted.current) setError(errorText(e));
    });
  }, [change, clearTimer]);

  const stop = useCallback(async (): Promise<string | null> => {
    if (stateRef.current !== "recording") return null;
    clearTimer();
    change("transcribing");
    setLevel(0);
    try {
      const r = await attempt(() => commands.stopDictation());
      if (!mounted.current) return null;
      setElapsed(0);
      change("idle");
      const text = r.text.trim();
      if (text === "") {
        setError("Didn't catch anything.");
        return null;
      }
      setError(null);
      onTextRef.current?.(text);
      return text;
    } catch (e) {
      if (!mounted.current) return null;
      setElapsed(0);
      change("idle");
      setError(errorText(e));
      return null;
    }
  }, [change, clearTimer]);

  const start = useCallback(() => {
    if (stateRef.current !== "idle") return;
    setError(null);
    change("recording");
    setLevel(0);
    setElapsed(0);
    clearTimer();
    timer.current = setInterval(() => {
      if (stateRef.current === "recording") setElapsed((n) => n + 1);
    }, 1000);
    attempt(() => commands.startDictation()).catch((e: unknown) => {
      if (!mounted.current || stateRef.current !== "recording") return;
      clearTimer();
      change("idle");
      setError(errorText(e));
    });
  }, [change, clearTimer]);

  useEffect(() => {
    mounted.current = true;
    let live = true;
    let stopLevel: (() => void) | null = null;
    let stopLimit: (() => void) | null = null;
    try {
      void Promise.resolve(
        events.voiceLevel.listen((e) => {
          if (!mounted.current || stateRef.current !== "recording") return;
          const v: VoiceLevel = e.payload;
          const n = v.level ?? 0;
          setLevel(Math.min(1, Math.max(0, n)));
        }),
      )
        .then((un) => {
          if (live) stopLevel = un;
          else un();
        })
        .catch(() => undefined);
    } catch {
      // Not inside the app: no level events.
    }
    try {
      void Promise.resolve(
        events.voiceLimit.listen(() => {
          if (stateRef.current === "recording") void stop();
        }),
      )
        .then((un) => {
          if (live) stopLimit = un;
          else un();
        })
        .catch(() => undefined);
    } catch {
      // Not inside the app: no limit events.
    }
    return () => {
      mounted.current = false;
      live = false;
      stopLevel?.();
      stopLimit?.();
      clearTimer();
      if (stateRef.current === "recording") {
        stateRef.current = "idle";
        attempt(() => commands.cancelDictation()).catch(() => undefined);
      }
    };
  }, [clearTimer, stop]);

  return { state, level, elapsed, error, start, stop, cancel };
}
