import { useCallback, useEffect, useRef, useState } from "react";
import {
  commands,
  events,
  type ConversationId,
  type PictureAddonDownload,
  type PictureStatus,
} from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

export interface PictureProgress {
  downloaded: number;
  total: number | null;
}

export interface PictureStatusApi {
  status: PictureStatus | null;
  download: () => void;
  cancel: () => void;
  progress: PictureProgress | null;
  problem: string | null;
}

/**
 * What a picture on this page would meet. Asked again when the page or model
 * changes, and after an add-on download finishes.
 */
export function usePictureStatus(
  conversationId: ConversationId | null,
  modelKey: string,
  active: boolean,
): PictureStatusApi {
  const [loaded, setLoaded] = useState<{ key: string; status: PictureStatus } | null>(null);
  const [progress, setProgress] = useState<PictureProgress | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [reload, setReload] = useState(0);
  const key = `${String(conversationId)}|${modelKey}`;
  const status = active && loaded?.key === key ? loaded.status : null;
  const modelId = status?.modelId ?? null;
  const modelIdRef = useRef<number | null>(null);
  const listenReady = useRef<Promise<void>>(Promise.resolve());
  useEffect(() => {
    modelIdRef.current = modelId;
  });

  useEffect(() => {
    if (!active) return;
    let live = true;
    let unlisten: (() => void) | null = null;
    const onEvent = (p: PictureAddonDownload) => {
      if (!live) return;
      if (p.state === "done") {
        setProgress(null);
        setProblem(null);
        setReload((n) => n + 1);
        return;
      }
      if (modelIdRef.current !== null && p.modelId !== modelIdRef.current) return;
      if (p.state === "running") {
        setProblem(null);
        setProgress({ downloaded: p.downloaded, total: p.total });
      } else if (p.state === "paused") {
        setProgress(null);
      } else {
        setProgress(null);
        setProblem(p.message ?? "The download stopped. Try again.");
      }
    };
    try {
      listenReady.current = events.picturesAddonDownload
        .listen((e) => {
          onEvent(e.payload);
        })
        .then((u) => {
          if (live) unlisten = u;
          else u();
        });
    } catch {
      // Not inside the app: no download events.
    }
    void listenReady.current.catch(() => undefined);
    return () => {
      live = false;
      unlisten?.();
    };
  }, [active]);

  useEffect(() => {
    if (!active) return;
    let live = true;
    commands.pictureStatus(conversationId).then(
      (s) => {
        if (live) setLoaded({ key, status: s });
      },
      (e: unknown) => {
        if (live) setProblem(errorText(e));
      },
    );
    return () => {
      live = false;
    };
  }, [active, conversationId, key, reload]);

  const download = useCallback(() => {
    const id = modelId;
    if (id === null) return;
    setProblem(null);
    void (async () => {
      try {
        await listenReady.current;
        await commands.downloadPictureAddon(id);
      } catch (e) {
        setProblem(errorText(e));
      }
    })();
  }, [modelId]);

  const cancel = useCallback(() => {
    commands.cancelPictureAddonDownload().catch(() => undefined);
  }, []);

  return { status, download, cancel, progress, problem };
}
