import { useCallback, useEffect, useRef, useState } from "react";
import { save } from "@tauri-apps/plugin-dialog";
import { commands, events, type Canvas, type ConversationId } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

/** How long after the last edit the canvas is saved. */
export const SAVE_DELAY_MS = 500;

const SAVE_EXTENSIONS: Record<string, string> = {
  python: "py",
  javascript: "js",
  typescript: "ts",
  rust: "rs",
  json: "json",
  html: "html",
  css: "css",
  bash: "sh",
  shell: "sh",
  sql: "sql",
};

export interface CanvasApi {
  canvas: Canvas | null;
  text: string;
  isOpen: boolean;
  error: string | null;
  openWith: (title: string, lang: string | null, content: string) => Promise<void>;
  edit: (text: string) => void;
  flush: () => Promise<void>;
  close: () => Promise<void>;
  reopen: () => Promise<void>;
  undo: () => Promise<void>;
  saveAs: () => Promise<void>;
  dismissError: () => void;
}

/**
 * The page's canvas: loaded with the page, saved shortly after each edit,
 * and reloaded when a reply rewrites it.
 */
export function useCanvas(conversationId: ConversationId | null): CanvasApi {
  const [canvas, setCanvas] = useState<Canvas | null>(null);
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [shownId, setShownId] = useState(conversationId);

  const pageRef = useRef(conversationId);
  const canvasRef = useRef<Canvas | null>(null);
  const textRef = useRef("");
  const pendingRef = useRef<{ id: ConversationId; text: string } | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const loadSeq = useRef(0);

  // Another page: nothing from the old one shows while its canvas loads.
  if (shownId !== conversationId) {
    setShownId(conversationId);
    setCanvas(null);
    setText("");
    setError(null);
  }

  const apply = useCallback((next: Canvas | null, content: string) => {
    canvasRef.current = next;
    textRef.current = content;
    setCanvas(next);
    setText(content);
  }, []);

  const load = useCallback(
    async (id: ConversationId) => {
      const seq = ++loadSeq.current;
      try {
        const c = await commands.getCanvas(id);
        if (seq !== loadSeq.current || pageRef.current !== id) return;
        apply(c, c?.content ?? "");
      } catch (e) {
        if (seq === loadSeq.current && pageRef.current === id) setError(errorText(e));
      }
    },
    [apply],
  );

  const flush = useCallback(async () => {
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    const pending = pendingRef.current;
    pendingRef.current = null;
    if (pending === null) return;
    try {
      await commands.saveCanvas(pending.id, pending.text);
    } catch (e) {
      if (pageRef.current === pending.id) setError(errorText(e));
    }
  }, []);

  // Page changes: save any pending edit for the old page, then load the new one.
  useEffect(() => {
    const old = pageRef.current;
    pageRef.current = conversationId;
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    const pending = pendingRef.current;
    pendingRef.current = null;
    if (pending !== null && pending.id === old) {
      void commands.saveCanvas(pending.id, pending.text).catch((e: unknown) => {
        if (pageRef.current === pending.id) setError(errorText(e));
      });
    }
    canvasRef.current = null;
    textRef.current = "";
    if (conversationId === null) {
      loadSeq.current++;
      return;
    }
    // eslint-disable-next-line react-hooks/set-state-in-effect -- the canvas arrives from the load after it resolves
    void load(conversationId);
  }, [conversationId, load]);

  // A reply rewrote the canvas: read it back.
  useEffect(() => {
    let gone = false;
    let stop: (() => void) | null = null;
    try {
      void events.chatStream
        .listen((e) => {
          if (e.payload.kind !== "canvas") return;
          const id = pageRef.current;
          if (id === null) return;
          void load(id);
        })
        .then((un) => {
          if (gone) un();
          else stop = un;
        })
        .catch(() => undefined);
    } catch {
      // Not inside the app: no stream events.
    }
    return () => {
      gone = true;
      stop?.();
    };
  }, [load]);

  // Leaving the app saves the last edit.
  useEffect(
    () => () => {
      if (timerRef.current !== null) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
      const pending = pendingRef.current;
      pendingRef.current = null;
      if (pending !== null) {
        void commands.saveCanvas(pending.id, pending.text).catch(() => undefined);
      }
    },
    [],
  );

  const edit = useCallback(
    (next: string) => {
      textRef.current = next;
      setText(next);
      const id = pageRef.current;
      if (id === null || canvasRef.current === null) return;
      pendingRef.current = { id, text: next };
      if (timerRef.current !== null) clearTimeout(timerRef.current);
      timerRef.current = setTimeout(() => {
        timerRef.current = null;
        void flush();
      }, SAVE_DELAY_MS);
    },
    [flush],
  );

  const openWith = useCallback(
    async (title: string, lang: string | null, content: string) => {
      const id = pageRef.current;
      if (id === null) return;
      await flush();
      try {
        const c = await commands.openCanvas(id, title, lang, content);
        if (pageRef.current !== id) return;
        apply(c, c.content);
      } catch (e) {
        if (pageRef.current === id) setError(errorText(e));
      }
    },
    [apply, flush],
  );

  const close = useCallback(async () => {
    const id = pageRef.current;
    if (id === null) return;
    await flush();
    try {
      await commands.setCanvasOpen(id, false);
      if (pageRef.current !== id) return;
      const cur = canvasRef.current;
      if (cur !== null) apply({ ...cur, open: false }, textRef.current);
    } catch (e) {
      if (pageRef.current === id) setError(errorText(e));
    }
  }, [apply, flush]);

  const reopen = useCallback(async () => {
    const id = pageRef.current;
    if (id === null) return;
    try {
      await commands.setCanvasOpen(id, true);
      if (pageRef.current !== id) return;
      const cur = canvasRef.current;
      if (cur !== null) apply({ ...cur, open: true }, textRef.current);
    } catch (e) {
      if (pageRef.current === id) setError(errorText(e));
    }
  }, [apply]);

  const undo = useCallback(async () => {
    const id = pageRef.current;
    if (id === null) return;
    await flush();
    try {
      const c = await commands.undoCanvas(id);
      if (pageRef.current !== id) return;
      apply(c, c.content);
    } catch (e) {
      if (pageRef.current === id) setError(errorText(e));
    }
  }, [apply, flush]);

  const saveAs = useCallback(async () => {
    const id = pageRef.current;
    const c = canvasRef.current;
    if (id === null || c === null) return;
    const cleaned = c.title
      .replace(/[^\p{L}\p{N} _.-]+/gu, " ")
      .replace(/\s+/g, " ")
      .trim();
    const base = cleaned === "" ? "page" : cleaned.slice(0, 60);
    const lang = c.lang === null ? null : c.lang.trim().toLowerCase();
    const ext = lang === null ? "md" : (SAVE_EXTENSIONS[lang] ?? "txt");
    let path: string | null;
    try {
      path = await save({
        title: "Save the canvas",
        defaultPath: `${base}.${ext}`,
      });
    } catch (e) {
      if (pageRef.current === id) setError(errorText(e));
      return;
    }
    if (path === null) return;
    await flush();
    if (pageRef.current !== id) return;
    try {
      await commands.saveCanvasFile(id, path);
    } catch (e) {
      if (pageRef.current === id) setError(errorText(e));
    }
  }, [flush]);

  const dismissError = useCallback(() => {
    setError(null);
  }, []);

  return {
    canvas,
    text,
    isOpen: canvas !== null && canvas.open,
    error,
    openWith,
    edit,
    flush,
    close,
    reopen,
    undo,
    saveAs,
    dismissError,
  };
}
