import { useCallback, useEffect, useRef, useState } from "react";
import {
  commands,
  events,
  type SpeechModelDownload,
  type SpeechModelStatus,
} from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

function attempt<T>(run: () => Promise<T>): Promise<T> {
  try {
    return Promise.resolve(run());
  } catch (e) {
    return Promise.reject(e instanceof Error ? e : new Error(String(e)));
  }
}

/** The one-time speech model: whether it is installed, its download progress and the two commands. */
export function useSpeechModel() {
  const [status, setStatus] = useState<SpeechModelStatus | null>(null);
  const [progress, setProgress] = useState<SpeechModelDownload | null>(null);
  const [error, setError] = useState<string | null>(null);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    let live = true;
    let stop: (() => void) | null = null;
    const loadStatus = () => {
      attempt(() => commands.speechModelStatus())
        .then(
          (s) => {
            if (mounted.current) setStatus(s);
          },
          () => undefined,
        )
        .catch(() => undefined);
    };
    loadStatus();
    try {
      void Promise.resolve(
        events.voiceModelDownload.listen((e) => {
          if (!mounted.current) return;
          const p = e.payload;
          if (p.state === "done") {
            setProgress(null);
            setError(null);
            loadStatus();
          } else if (p.state === "error") {
            setProgress(p);
            setError(p.message ?? "The download stopped. Try again.");
          } else {
            setProgress(p);
          }
        }),
      )
        .then((un) => {
          if (live) stop = un;
          else un();
        })
        .catch(() => undefined);
    } catch {
      // Not inside the app: no download events.
    }
    return () => {
      mounted.current = false;
      live = false;
      stop?.();
    };
  }, []);

  const download = useCallback(() => {
    setError(null);
    attempt(() => commands.downloadSpeechModel()).catch((e: unknown) => {
      if (mounted.current) setError(errorText(e));
    });
  }, []);

  const cancel = useCallback(() => {
    attempt(() => commands.cancelSpeechModelDownload()).catch(() => undefined);
  }, []);

  return { status, progress, error, download, cancel };
}
