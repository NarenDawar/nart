// Development only: a stand-in for the Tauri IPC so the interface can be
// opened in a plain browser and screenshotted. Vite swaps it in for
// `@tauri-apps/api/core` and `@tauri-apps/api/event` only when the dev server
// runs with MOSS_MOCK_IPC=1 (see vite.config.ts); it is never in a build.
//
// Pick a scene with `?scene=` (chat, empty, warn, long) and a theme with
// `?theme=dark` or `?theme=light`.
import type {
  ChatStream,
  ConversationSummary,
  Message,
  SendResult,
  Thread,
  ThreadMessage,
} from "../ipc/bindings";

type Handler = (e: { event: string; id: number; payload: unknown }) => void;

const handlers = new Map<string, Set<Handler>>();
const params = new URLSearchParams(location.search);
const scene = params.get("scene") ?? "chat";

const now = Date.now();
const hour = 3_600_000;
const day = 24 * hour;

let pages: ConversationSummary[] = [
  page(1, "A quiet weekend with mountains", now - 0.2 * hour),
  page(2, "Rewrite my cover letter", now - 3 * hour),
  page(3, "Sourdough starter timeline", now - 1.1 * day),
  page(4, "What does a GPU actually do?", now - 3 * day),
  page(5, "Plant care for a north window", now - 5 * day),
  page(6, "Reading list for the winter", now - 20 * day),
  page(7, "Notes on the Lisbon trip", now - 45 * day),
];

function page(id: number, title: string, updatedAt: number): ConversationSummary {
  return {
    id,
    title,
    createdAt: updatedAt - hour,
    updatedAt,
    modelId: null,
    activeLeafId: null,
    pinned: false,
  };
}

let nextId = 1000;

function m(
  id: number,
  role: "user" | "assistant",
  content: string,
  parentId: number | null,
  status: Message["status"] = "complete",
): Message {
  return {
    id,
    conversationId: 1,
    parentId,
    role,
    content,
    status,
    modelId: null,
    tokenCount: null,
    createdAt: id,
  };
}

const REPLY_1 = `Then I'd skip the national parks in peak season and look at smaller towns near state forests. Two that fit:

- **Highlands, NC** is about three and a half hours from Atlanta, with waterfalls a short walk from town.
- **Damascus, VA** sits where several trails meet and is quiet outside October.

Both have cabins you can book a week out, which is rare for anywhere this pretty.`;

const REPLY_2 = `Here is a small script that checks the drive time from your address to each town, so you can rule out anything over four hours:

\`\`\`python
import json
from urllib.parse import quote

TOWNS = ["Highlands, NC", "Damascus, VA", "Blowing Rock, NC"]

def too_far(minutes: int, limit: int = 240) -> bool:
    # Anything over four hours is out
    return minutes > limit

for town in TOWNS:
    print(f"Checking {town}...")
\`\`\`

Run it with your own address and it prints one line per town. The \`limit\` is in minutes.`;

const REPLY_3 = `Pack for cool mornings even in late spring. A few things worth bringing:

1. A light rain shell, since afternoon showers are common.
2. Shoes with real grip for the wet rocks near the falls.
3. Cash, because some trailhead parking takes only that.

> The quietest hours at the falls are before nine in the morning.`;

function chatThread(): Thread {
  const msgs: ThreadMessage[] = [
    tm(m(1, "user", "I want a weekend away somewhere green. Ideas?", null)),
    tm(
      m(
        2,
        "assistant",
        "Happy to help. Do you have a rough drive time in mind, and do you want hiking or just somewhere slow?",
        1,
      ),
    ),
    tm(m(3, "user", "Somewhere I can drive to in under four hours. I don't want crowds.", 2), {
      index: 1,
      count: 2,
      ids: [30, 3],
    }),
    tm(m(4, "assistant", REPLY_1, 3), { index: 1, count: 3, ids: [40, 4, 41] }),
    tm(m(5, "user", "Could you help me check the drive times?", 4)),
    tm(m(6, "assistant", REPLY_2, 5)),
    tm(m(7, "user", "And what should I pack?", 6)),
    tm(m(8, "assistant", REPLY_3, 7)),
    tm(m(9, "user", "Last thing: is May too early for the waterfalls?", 8)),
    tm(
      m(
        10,
        "assistant",
        "May is a good time. The falls run full after the spring rains, and",
        9,
        "interrupted",
      ),
    ),
  ];
  return {
    conversationId: 1,
    title: "A quiet weekend with mountains",
    leafId: 10,
    messages: msgs,
    condensations: [
      {
        afterMessageId: 2,
        summary:
          "The user wants a green weekend getaway within four hours' drive, without crowds. They asked whether they prefer hiking or a slow trip; not answered yet.",
      },
    ],
    memory: {
      used: scene === "warn" ? 1740 : 946,
      capacity: 2048,
      state: { kind: scene === "warn" ? "warn" : "ok" },
    },
  };
}

function tm(message: Message, siblings?: ThreadMessage["siblings"]): ThreadMessage {
  return {
    message,
    siblings: siblings ?? { index: 0, count: 1, ids: [message.id] },
    attachments: [],
  };
}

const threads = new Map<number, Thread>();
threads.set(1, chatThread());

function emit(event: Omit<ChatStream, "lengthLimited"> & { lengthLimited?: boolean }) {
  const payload: ChatStream = { lengthLimited: false, ...event };
  for (const h of handlers.get("chat://stream") ?? [])
    h({ event: "chat://stream", id: 0, payload });
}

const STREAM_TEXT =
  "Yes, May works well. The falls are at their fullest after the April rains, the trails are open, and the summer crowds have not arrived yet. Go midweek if you can, and start early.";

function streamReply(threadId: number, userText: string, parentId: number | null): SendResult {
  const t = threads.get(threadId) ?? emptyThread(threadId);
  const userId = nextId++;
  const replyId = nextId++;
  const user = m(userId, "user", userText, parentId);
  const reply = m(replyId, "assistant", "", userId, "streaming");
  user.conversationId = threadId;
  reply.conversationId = threadId;
  t.messages.push(tm(user), tm(reply));
  t.leafId = replyId;
  threads.set(threadId, t);
  const words = STREAM_TEXT.split(/(?= )/);
  let i = 0;
  const tick = () => {
    if (stopped.has(replyId)) {
      reply.status = "stopped";
      emit({ assistantMessageId: replyId, kind: "stopped", text: null });
      return;
    }
    const w = words[i++];
    if (w === undefined) {
      reply.status = "complete";
      if (t.memory)
        t.memory = { ...t.memory, used: Math.min(t.memory.capacity, t.memory.used + 90) };
      emit({ assistantMessageId: replyId, kind: "done", text: null });
      if (t.title === "New page") {
        t.title = "May at the waterfalls";
        const p = pages.find((x) => x.id === threadId);
        if (p) p.title = t.title;
        emit({ assistantMessageId: replyId, kind: "title", text: t.title });
      }
      return;
    }
    reply.content += w;
    emit({ assistantMessageId: replyId, kind: "token", text: w });
    setTimeout(tick, scene === "long" ? 400 : 70);
  };
  setTimeout(tick, 300);
  return { conversationId: threadId, userMessageId: userId, assistantMessageId: replyId };
}

const stopped = new Set<number>();

function emptyThread(id: number): Thread {
  return {
    conversationId: id,
    title: "New page",
    leafId: null,
    messages: [],
    condensations: [],
    memory: { used: 40, capacity: 2048, state: { kind: "ok" } },
  };
}

const clone = <T>(v: T): T => structuredClone(v);
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

export async function invoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  await wait(scene === "loading" && cmd === "get_thread" ? 60_000 : 40);
  switch (cmd) {
    case "list_conversations": {
      const q = typeof args["search"] === "string" ? args["search"].toLowerCase() : "";
      const list = q ? pages.filter((p) => p.title.toLowerCase().includes(q)) : pages;
      return clone([...list].sort((a, b) => b.updatedAt - a.updatedAt)) as T;
    }
    case "get_thread": {
      const id = args["conversationId"] as number;
      return clone(threads.get(id) ?? emptyThread(id)) as T;
    }
    case "send_message": {
      let id = args["conversationId"] as number | null;
      if (id === null) {
        id = nextId++;
        pages = [page(id, "New page", Date.now()), ...pages];
        threads.set(id, emptyThread(id));
      }
      await wait(scene === "warn" ? 1800 : 200);
      return streamReply(
        id,
        args["text"] as string,
        (args["parentId"] as number | null) ?? null,
      ) as T;
    }
    case "attach_file": {
      const path = String(args["path"]);
      const filename = path.split(/[/\\]/).pop() ?? path;
      return {
        id: nextId++,
        filename,
        tokens: filename.includes("big") ? 9400 : 1240,
        byteSize: 5200,
        room: 3100,
      } as T;
    }
    case "drop_attachment":
      return undefined as T;
    case "plugin:dialog|open":
      // Scene "files": picking returns two files, the second too big for the page.
      return (
        scene === "files" ? ["/home/me/budget-2026.csv", "/home/me/big-annual-report.pdf"] : null
      ) as T;
    case "regenerate":
    case "edit_message":
      // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- Tauri rejects with the AppError object
      return Promise.reject(
        appError("engine_unavailable", "No model is running yet. Choose a model, then try again."),
      );
    case "stop_generation":
      stopped.add(args["assistantMessageId"] as number);
      return undefined as T;
    case "switch_branch":
      return clone(threads.get(1) ?? emptyThread(1)) as T;
    case "rename_conversation": {
      const p = pages.find((x) => x.id === args["conversationId"]);
      if (p) p.title = String(args["title"]).trim();
      return clone(p?.title ?? "") as T;
    }
    case "delete_conversation":
      pages = pages.filter((x) => x.id !== args["conversationId"]);
      return null as T;
    default:
      // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- Tauri rejects with the AppError object
      return Promise.reject(appError("invalid", `Unknown command ${cmd}`));
  }
}

export type InvokeOptions = Record<string, never>;

export function listen(event: string, handler: Handler): Promise<() => void> {
  let set = handlers.get(event);
  if (!set) handlers.set(event, (set = new Set()));
  set.add(handler);
  return Promise.resolve(() => set.delete(handler));
}

export const once = listen;
export const emitTo = () => Promise.resolve();
export { emitEvent as emit };
function emitEvent() {
  return Promise.resolve();
}

export type Event<T> = { event: string; id: number; payload: T };
export type EventCallback<T> = (e: Event<T>) => void;
export type EventTarget = string;

const theme = params.get("theme");
if (theme === "dark" || theme === "light") {
  queueMicrotask(() => {
    document.documentElement.dataset["theme"] = theme;
  });
}

/** Commands reject with the `AppError` wire shape, not an Error. */
function appError(kind: string, message: string) {
  return { kind, message };
}
