import { useCallback, useEffect, useRef, useState } from "react";
import {
  commands,
  events,
  type SearchModelDownload,
  type SearchModelStatus,
} from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

/**
 * The one-time search model: whether it is installed, its download progress
 * and the two commands that start or pause the download.
 */
export function useSearchModel() {
  const [status, setStatus] = useState<SearchModelStatus | null>(null);
  const [progress, setProgress] = useState<SearchModelDownload | null>(null);
  const [error, setError] = useState<string | null>(null);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    commands.searchModelStatus().then(
      (s) => {
        if (mounted.current) setStatus(s);
      },
      () => undefined,
    );
    const unlisten = events.ragSearchModelDownload.listen((e) => {
      if (!mounted.current) return;
      const p = e.payload;
      if (p.state === "done") {
        setProgress(null);
        commands.searchModelStatus().then(
          (s) => {
            if (mounted.current) setStatus(s);
          },
          () => undefined,
        );
      } else if (p.state === "error") {
        setProgress(p);
        setError(p.message);
      } else {
        setProgress(p);
      }
    });
    return () => {
      mounted.current = false;
      void unlisten.then((stop) => {
        stop();
      });
    };
  }, []);

  const download = useCallback(() => {
    setError(null);
    commands.downloadSearchModel().catch((e: unknown) => {
      if (mounted.current) setError(errorText(e));
    });
  }, []);

  const cancel = useCallback(() => {
    void commands.cancelSearchModelDownload();
  }, []);

  return { status, progress, error, download, cancel };
}
