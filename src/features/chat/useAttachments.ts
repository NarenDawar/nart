import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  commands,
  type AttachmentInfo,
  type ConversationId,
  type MessageId,
} from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

/** A file picked for the next message. */
export interface Chip {
  id: number;
  filename: string;
  tokens: number;
  byteSize: number;
  /** Set when the file cannot fit the room left on the page. */
  tooBig: { needs: number; room: number } | null;
}

/** "9,400": thousands separators that do not depend on the computer's locale. */
export function formatCount(n: number): string {
  return n.toLocaleString("en-US");
}

/** The words a chip shows for a file that does not fit. */
export function tooBigText(t: { needs: number; room: number }): string {
  return `Too big: needs ${formatCount(t.needs)}, room for ${formatCount(t.room)}`;
}

/** Whether a drop position (physical pixels) lands inside `rect` (CSS pixels). */
export function insideRect(
  pos: { x: number; y: number },
  rect: { left: number; right: number; top: number; bottom: number },
  scale: number,
): boolean {
  const x = pos.x / scale;
  const y = pos.y / scale;
  return x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
}

const EXTENSIONS = [
  "txt",
  "md",
  "csv",
  "json",
  "pdf",
  "log",
  "yaml",
  "yml",
  "toml",
  "xml",
  "html",
  "css",
  "js",
  "ts",
  "tsx",
  "jsx",
  "py",
  "rs",
  "go",
  "java",
  "c",
  "h",
  "cpp",
  "cs",
  "rb",
  "php",
  "sh",
  "sql",
  "lua",
  "luau",
];

export interface AttachmentsApi {
  chips: Chip[];
  /** A plain message about a file that could not be attached. */
  problem: string | null;
  /** A file is being read. */
  reading: boolean;
  /** Some file is too big for the page: nothing can be sent until it is removed. */
  blocked: boolean;
  /** A file is being dragged over the composer. */
  dragging: boolean;
  pick: () => Promise<void>;
  add: (paths: string[]) => Promise<void>;
  remove: (id: number) => void;
  dismissProblem: () => void;
  /** Hands the chips to a send and empties the row. */
  take: () => Chip[];
  /** Puts chips back after a send that did not go through. */
  restore: (chips: Chip[]) => void;
}

/**
 * The files picked for the next message. They are read when picked (the
 * command counts their tokens and holds them) and sent by id.
 *
 * `dropZone` is the composer: a file dropped on the window lands here only
 * when it is released over that element.
 */
export function useAttachments(
  conversationId: ConversationId | null,
  leafId: MessageId | null,
  enabled: boolean,
  dropZone: RefObject<HTMLElement | null>,
): AttachmentsApi {
  const [chips, setChips] = useState<Chip[]>([]);
  const [problem, setProblem] = useState<string | null>(null);
  const [reading, setReading] = useState(false);
  const [dragging, setDragging] = useState(false);
  const chipsRef = useRef(chips);
  const where = useRef({ conversationId, leafId, enabled });
  /** Bumped on a page change, so a file read for the old page is dropped. */
  const gen = useRef(0);
  /** Files are read one after another, so each sees the room the last one left. */
  const queue = useRef<Promise<void>>(Promise.resolve());
  useEffect(() => {
    chipsRef.current = chips;
    where.current = { conversationId, leafId, enabled };
  });

  // Another page: its files do not follow.
  const prevPage = useRef(conversationId);
  useEffect(() => {
    if (prevPage.current === conversationId) return;
    prevPage.current = conversationId;
    gen.current++;
    for (const c of chipsRef.current) void commands.dropAttachment(c.id).catch(() => undefined);
    setChips([]);
    setProblem(null);
  }, [conversationId]);

  const readOne = useCallback(async (path: string, myGen: number) => {
    setReading(true);
    try {
      const w = where.current;
      const info: AttachmentInfo = await commands.attachFile(path, w.conversationId, w.leafId);
      if (myGen !== gen.current) {
        void commands.dropAttachment(info.id).catch(() => undefined);
        return;
      }
      // Room is what the page had before this file, less the files already chosen.
      const taken = chipsRef.current.reduce((n, c) => n + (c.tooBig ? 0 : c.tokens), 0);
      const room = Math.max(0, info.room - taken);
      const chip: Chip = {
        id: info.id,
        filename: info.filename,
        tokens: info.tokens,
        byteSize: info.byteSize,
        tooBig: info.tokens > room ? { needs: info.tokens, room } : null,
      };
      chipsRef.current = [...chipsRef.current, chip];
      setChips(chipsRef.current);
    } catch (e) {
      if (myGen === gen.current) setProblem(errorText(e));
    } finally {
      setReading(false);
    }
  }, []);

  const add = useCallback(
    (paths: string[]) => {
      if (!where.current.enabled || paths.length === 0) return Promise.resolve();
      setProblem(null);
      const myGen = gen.current;
      const run = queue.current.then(async () => {
        for (const p of paths) await readOne(p, myGen);
      });
      queue.current = run.catch(() => undefined);
      return run;
    },
    [readOne],
  );

  const pick = useCallback(async () => {
    if (!where.current.enabled) return;
    let chosen: string | string[] | null;
    try {
      chosen = await open({
        multiple: true,
        directory: false,
        title: "Attach files",
        filters: [{ name: "Text, code and PDF", extensions: EXTENSIONS }],
      });
    } catch {
      setProblem("The file picker could not be opened. Try dragging the file onto the page.");
      return;
    }
    if (chosen === null) return;
    await add(Array.isArray(chosen) ? chosen : [chosen]);
  }, [add]);

  // Files dropped from the desktop (the webview reports paths, not file objects).
  useEffect(() => {
    let off: (() => void) | null = null;
    let gone = false;
    const over = (pos: { x: number; y: number }) => {
      const el = dropZone.current;
      return el !== null && insideRect(pos, el.getBoundingClientRect(), window.devicePixelRatio);
    };
    try {
      getCurrentWebview()
        .onDragDropEvent((ev) => {
          const p = ev.payload;
          if (p.type === "leave") setDragging(false);
          else if (p.type === "drop") {
            setDragging(false);
            if (over(p.position)) void add(p.paths);
          } else setDragging(where.current.enabled && over(p.position));
        })
        .then((fn) => {
          if (gone) fn();
          else off = fn;
        })
        .catch(() => undefined);
    } catch {
      // Not inside the app (a plain browser): dropping files is not available.
    }
    return () => {
      gone = true;
      off?.();
    };
  }, [add, dropZone]);

  const remove = useCallback((id: number) => {
    chipsRef.current = chipsRef.current.filter((c) => c.id !== id);
    setChips(chipsRef.current);
    void commands.dropAttachment(id).catch(() => undefined);
  }, []);

  const take = useCallback(() => {
    const out = chipsRef.current;
    chipsRef.current = [];
    setChips([]);
    return out;
  }, []);

  const restore = useCallback((back: Chip[]) => {
    chipsRef.current = [...back, ...chipsRef.current];
    setChips(chipsRef.current);
  }, []);

  return {
    chips,
    problem,
    reading,
    blocked: chips.some((c) => c.tooBig !== null),
    dragging,
    pick,
    add,
    remove,
    dismissProblem: useCallback(() => {
      setProblem(null);
    }, []),
    take,
    restore,
  };
}
