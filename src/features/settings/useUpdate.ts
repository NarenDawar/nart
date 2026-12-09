import { useCallback, useEffect, useRef, useState } from "react";
import { commands, events, type UpdateView } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

export type UpdateResult = "none" | "found" | "failed" | null;

export interface UpdateState {
  available: UpdateView | null;
  checking: boolean;
  result: UpdateResult;
  error: string | null;
  installing: boolean;
  progress: { downloaded: number; total: number | null } | null;
  check(): void;
  install(): void;
}

/** The update found by the last check, and the two actions on it. */
export function useUpdate(): UpdateState {
  const [available, setAvailable] = useState<UpdateView | null>(null);
  const [checking, setChecking] = useState(false);
  const [result, setResult] = useState<UpdateResult>(null);
  const [error, setError] = useState<string | null>(null);
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<UpdateState["progress"]>(null);

  const mounted = useRef(true);
  const checkingRef = useRef(false);
  const installingRef = useRef(false);

  useEffect(() => {
    mounted.current = true;
    commands.availableUpdate().then(
      (v) => {
        if (mounted.current) setAvailable(v);
      },
      () => undefined,
    );
    const unlisten = events.updateProgress.listen((e) => {
      if (mounted.current) setProgress(e.payload);
    });
    return () => {
      mounted.current = false;
      void unlisten.then((stop) => {
        stop();
      });
    };
  }, []);

  const check = useCallback(() => {
    if (checkingRef.current) return;
    checkingRef.current = true;
    setChecking(true);
    setError(null);
    setResult(null);
    const done = () => {
      checkingRef.current = false;
      if (mounted.current) setChecking(false);
    };
    commands.checkForUpdate().then(
      (value) => {
        done();
        if (!mounted.current) return;
        if (value === null) {
          setAvailable(null);
          setResult("none");
        } else {
          setAvailable(value);
          setResult("found");
        }
      },
      (e: unknown) => {
        done();
        if (!mounted.current) return;
        setResult("failed");
        setError(errorText(e));
      },
    );
  }, []);

  const install = useCallback(() => {
    if (installingRef.current) return;
    installingRef.current = true;
    setInstalling(true);
    setError(null);
    setProgress(null);
    commands.installUpdate().then(
      () => undefined,
      (e: unknown) => {
        installingRef.current = false;
        if (!mounted.current) return;
        setInstalling(false);
        setError(errorText(e));
      },
    );
  }, []);

  return { available, checking, result, error, installing, progress, check, install };
}
