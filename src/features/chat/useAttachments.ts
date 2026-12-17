import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  commands,
  type AttachmentInfo,
  type ConversationId,
  type MessageId,
  type PageRoom,
} from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

/** A file picked for the next message. */
export interface Chip {
  id: number;
  filename: string;
  tokens: number;
  byteSize: number;
  /** Present for a picture attachment. */
  picture: { thumb: string; width: number; height: number } | null;
  /** Set when the message could not hold this file even after older messages are condensed. */
  tooBig: { needs: number; room: number } | null;
}

type PickedFile = Omit<Chip, "tooBig">;

/**
 * Marks which files cannot fit and whether the rest need condensing.
 * `limit` is the most one message can hold on the page (the backend's own
 * threshold); `room` is what is free now. A file fits if, with the files
 * before it, it stays within `limit`; if the total passes `room`, older
 * messages are condensed when the message is sent.
 */
export function judge(
  picked: PickedFile[],
  space: PageRoom | null,
): { chips: Chip[]; willCondense: boolean } {
  let used = 0;
  const chips = picked.map((c): Chip => {
    if (space !== null && used + c.tokens > space.limit) {
      return { ...c, tooBig: { needs: c.tokens, room: Math.max(0, space.limit - used) } };
    }
    used += c.tokens;
    return { ...c, tooBig: null };
  });
  return { chips, willCondense: space !== null && used > space.room };
}

/** The file name at the end of a path, for "Reading ...". */
export function baseName(path: string): string {
  return path.split(/[/\\]/).pop() ?? path;
}

/** "9,400": thousands separators that do not depend on the computer's locale. */
export function formatCount(n: number): string {
  return n.toLocaleString("en-US");
}

/** The words a chip shows for a file that does not fit. */
export function tooBigText(t: { needs: number; room: number }): string {
  return `Too big: needs ${formatCount(t.needs)}, room for ${formatCount(t.room)}`;
}

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      resolve(typeof reader.result === "string" ? reader.result : "");
    };
    reader.onerror = () => {
      reject(reader.error ?? new Error("Could not read the picture."));
    };
    reader.readAsDataURL(file);
  });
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
  /** Names of the files being read right now. */
  reading: string[];
  /** Some file is too big for the page: nothing can be sent until it is removed. */
  blocked: boolean;
  /** The files fit only if older messages are condensed first. */
  willCondense: boolean;
  /** A file is being dragged over the composer. */
  dragging: boolean;
  pick: () => Promise<void>;
  add: (paths: string[]) => Promise<void>;
  addPictures: (files: File[]) => Promise<void>;
  remove: (id: number) => void;
  dismissProblem: () => void;
  /** Hands the chips to a send and empties the row. */
  take: () => Chip[];
  /** Puts chips back after a send that did not go through. */
  restore: (chips: Chip[]) => void;
}

/**
 * The files picked for the next message. They are read when picked (the
 * command counts their tokens and holds them) and sent by id. Which ones are
 * too big is worked out from the picked files and the page's room every time
 * either changes, so removing a file or switching branch updates the rest.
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
  const [picked, setPicked] = useState<PickedFile[]>([]);
  const [space, setSpace] = useState<PageRoom | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [reading, setReading] = useState<string[]>([]);
  const [dragging, setDragging] = useState(false);
  const pickedRef = useRef(picked);
  const where = useRef({ conversationId, leafId, enabled });
  /** Bumped on a page change, so a file read for the old page is dropped. */
  const gen = useRef(0);
  const roomSeq = useRef(0);
  /** Files are read one after another. */
  const queue = useRef<Promise<void>>(Promise.resolve());
  useEffect(() => {
    pickedRef.current = picked;
    where.current = { conversationId, leafId, enabled };
  });

  const { chips, willCondense } = useMemo(() => judge(picked, space), [picked, space]);

  // Another page: its files do not follow.
  const prevPage = useRef(conversationId);
  useEffect(() => {
    if (prevPage.current === conversationId) return;
    prevPage.current = conversationId;
    gen.current++;
    for (const c of pickedRef.current) void commands.dropAttachment(c.id).catch(() => undefined);
    pickedRef.current = [];
    setPicked([]);
    setSpace(null);
    setProblem(null);
    setReading([]);
  }, [conversationId]);

  // Another branch of the same page: the room changes, so ask again.
  const prevLeaf = useRef(leafId);
  useEffect(() => {
    if (prevLeaf.current === leafId) return;
    prevLeaf.current = leafId;
    if (pickedRef.current.length === 0) return;
    const seq = ++roomSeq.current;
    void Promise.resolve()
      .then(() => commands.pageRoom(conversationId, leafId))
      .then((r) => {
        if (seq === roomSeq.current) setSpace(r);
      })
      .catch(() => undefined);
  }, [conversationId, leafId]);

  const readOne = useCallback(
    async (name: string, attach: () => Promise<AttachmentInfo>, myGen: number) => {
      try {
        const info: AttachmentInfo = await attach();
        if (myGen !== gen.current) {
          void commands.dropAttachment(info.id).catch(() => undefined);
          return;
        }
        roomSeq.current++;
        setSpace({ room: info.room, limit: info.limit });
        pickedRef.current = [
          ...pickedRef.current,
          {
            id: info.id,
            filename: info.filename,
            tokens: info.tokens,
            byteSize: info.byteSize,
            picture: info.picture ?? null,
          },
        ];
        setPicked(pickedRef.current);
      } catch (e) {
        if (myGen === gen.current) setProblem(errorText(e));
      } finally {
        if (myGen === gen.current) {
          setReading((cur) => {
            const i = cur.indexOf(name);
            return i < 0 ? cur : [...cur.slice(0, i), ...cur.slice(i + 1)];
          });
        }
      }
    },
    [],
  );

  const add = useCallback(
    (paths: string[]) => {
      if (!where.current.enabled || paths.length === 0) return Promise.resolve();
      setProblem(null);
      const myGen = gen.current;
      setReading((cur) => [...cur, ...paths.map(baseName)]);
      const run = queue.current.then(async () => {
        for (const p of paths) {
          await readOne(
            baseName(p),
            () => {
              const w = where.current;
              return commands.attachFile(p, w.conversationId, w.leafId);
            },
            myGen,
          );
        }
      });
      queue.current = run.catch(() => undefined);
      return run;
    },
    [readOne],
  );

  const addPictures = useCallback(
    (files: File[]) => {
      if (!where.current.enabled || files.length === 0) return Promise.resolve();
      setProblem(null);
      const myGen = gen.current;
      const names = files.map((f) => f.name || "Pasted picture.png");
      setReading((cur) => [...cur, ...names]);
      const run = queue.current.then(async () => {
        for (const [i, file] of files.entries()) {
          const name = names[i] ?? "Pasted picture.png";
          await readOne(
            name,
            async () => {
              const dataUrl = await readFileAsDataUrl(file);
              const comma = dataUrl.indexOf(",");
              const base64 = comma >= 0 ? dataUrl.slice(comma + 1) : dataUrl;
              const w = where.current;
              return commands.attachPicture(base64, name, w.conversationId, w.leafId);
            },
            myGen,
          );
        }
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
        filters: [
          {
            name: "Files and pictures",
            extensions: [...EXTENSIONS, "png", "jpg", "jpeg", "webp", "gif", "bmp"],
          },
        ],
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
    pickedRef.current = pickedRef.current.filter((c) => c.id !== id);
    setPicked(pickedRef.current);
    void commands.dropAttachment(id).catch(() => undefined);
  }, []);

  const take = useCallback(() => {
    const out = judge(pickedRef.current, null).chips;
    pickedRef.current = [];
    setPicked([]);
    return out;
  }, []);

  const restore = useCallback((back: Chip[]) => {
    const plain = back.map((c) => ({
      id: c.id,
      filename: c.filename,
      tokens: c.tokens,
      byteSize: c.byteSize,
      picture: c.picture,
    }));
    pickedRef.current = [...plain, ...pickedRef.current];
    setPicked(pickedRef.current);
  }, []);

  return {
    chips,
    problem,
    reading,
    blocked: chips.some((c) => c.tooBig !== null),
    willCondense,
    dragging,
    pick,
    add,
    addPictures,
    remove,
    dismissProblem: useCallback(() => {
      setProblem(null);
    }, []),
    take,
    restore,
  };
}
