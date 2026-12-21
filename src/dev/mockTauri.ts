// Development only: a stand-in for the Tauri IPC so the interface can be
// opened in a plain browser and screenshotted. Vite swaps it in for
// `@tauri-apps/api/core` and `@tauri-apps/api/event` only when the dev server
// runs with MOSS_MOCK_IPC=1 (see vite.config.ts); it is never in a build.
//
// Pick a scene with `?scene=` (chat, empty, warn, long, thought-reply, setup, setup-error,
// setup-blocked, setup-cpu, keymissing, locked, missing-model, remote, remote-drop,
// remote-lan, remote-down, compare, compare-loading, compare-fail, compare-voted,
// compare-one-model, update-available, update-none, update-fail, update-installing,
// nvidia, nvidia-failed; `&hold=1` freezes setup progress) and a theme with
// `?theme=dark` or `?theme=light`. Settings (the sidebar button) also reads
// `?log=empty` (an empty network log) and `?advanced=1` (advanced shown).
import type {
  AboutView,
  Canvas,
  ChatStream,
  CompareStream,
  CompareSummary,
  CompareView,
  ConnectionView,
  ConversationSummary,
  HfFiles,
  HfRepo,
  IndexStatus,
  InstalledView,
  LibraryEntry,
  LibraryView,
  Message,
  ModelRef,
  PageModel,
  Preset,
  PresetInput,
  Project,
  ProjectId,
  RemoteView,
  SearchModelDownload,
  SearchModelStatus,
  SpeechModelStatus,
  SendResult,
  ServerSpec,
  Thread,
  ThreadMessage,
  Verdict,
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
  page(5, "Plant care for a north window", now - 5 * day, 1),
  page(6, "Reading list for the winter", now - 20 * day),
  page(7, "Notes on the Lisbon trip", now - 45 * day),
];

function page(
  id: number,
  title: string,
  updatedAt: number,
  projectId: ProjectId | null = null,
): ConversationSummary {
  return {
    id,
    title,
    createdAt: updatedAt - hour,
    updatedAt,
    modelId: null,
    activeLeafId: null,
    pinned: false,
    projectId,
  };
}

let projects: Project[] = [
  {
    id: 1,
    name: "Thesis",
    instructions: "Use British spelling.",
    folder: "C:\\Users\\me\\Documents\\Thesis",
    createdAt: now,
    pageCount: 0,
    indexedAt: Math.floor(now / 1000),
  },
];

/** A project with its page count worked out from the pages right now. */
function projectView(p: Project): Project {
  return { ...p, pageCount: pages.filter((x) => x.projectId === p.id).length };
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
    reasoning: null,
    thoughtMs: null,
    toolUses: [],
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

function tm(
  message: Message,
  siblings?: ThreadMessage["siblings"],
  sources: ThreadMessage["sources"] = [],
): ThreadMessage {
  return {
    message,
    siblings: siblings ?? { index: 0, count: 1, ids: [message.id] },
    attachments: [],
    sources,
    canvas: false,
    marker: null,
  };
}

const threads = new Map<number, Thread>();
threads.set(1, chatThread());

// ---- canvas ----

const canvases = new Map<number, Canvas>();
const canvasPrevious = new Map<number, string | null>();

// Project 1's own page: one reply made with folder excerpts, so the sources
// line can be seen in mock mode.
threads.set(5, {
  ...emptyThread(5),
  title: "Plant care for a north window",
  leafId: 52,
  messages: [
    tm(
      {
        ...m(51, "user", "Which plants will do well in a north-facing window?", null),
        conversationId: 5,
      },
      undefined,
      [
        { relPath: "notes/chapter-2.md", startLine: 14 },
        { relPath: "sources.bib", startLine: 1 },
      ],
    ),
    tm({
      ...m(
        52,
        "assistant",
        "Ferns, snake plants and pothos all cope with indirect light. Keep them near the glass but out of the midday sun, and let the soil dry a little between waterings.",
        51,
      ),
      conversationId: 5,
    }),
  ],
});

if (scene === "thought-reply") {
  threads.set(1, {
    ...emptyThread(1),
    title: "A thought",
    leafId: 2,
    messages: [
      tm(m(1, "user", "What should I bring?", null)),
      tm({
        ...m(2, "assistant", "A rain shell and good shoes.", 1),
        reasoning: "First, the question.\n\nThen the answer.",
        thoughtMs: 12_000,
      }),
    ],
  });
}

function emit(event: Omit<ChatStream, "lengthLimited"> & { lengthLimited?: boolean }) {
  const payload: ChatStream = { lengthLimited: false, ...event };
  for (const h of handlers.get("chat://stream") ?? [])
    h({ event: "chat://stream", id: 0, payload });
}

const pendingToolAsks = new Map<string, () => void>();

const STREAM_TEXT =
  "Yes, May works well. The falls are at their fullest after the April rains, the trails are open, and the summer crowds have not arrived yet. Go midweek if you can, and start early.";

function streamReply(
  threadId: number,
  userText: string,
  parentId: number | null,
  think = false,
): SendResult {
  const t = threads.get(threadId) ?? emptyThread(threadId);
  const userId = nextId++;
  const replyId = nextId++;
  const user = m(userId, "user", userText, parentId);
  const reply = m(replyId, "assistant", "", userId, "streaming");
  const toolUse = /\bcalculate\b/i.test(userText)
    ? { name: "calculate", label: "Calculated 6*7", output: "42", ok: true }
    : null;
  if (toolUse) reply.toolUses = [toolUse];
  user.conversationId = threadId;
  reply.conversationId = threadId;
  t.messages.push(tm(user), tm(reply));
  t.leafId = replyId;
  threads.set(threadId, t);
  const words = STREAM_TEXT.split(/(?= )/);
  const thoughts = think ? ["Let me", " work", " this out."] : [];
  const askConnection = /\bconnection\b/i.test(userText);
  const askCallId = `call-${String(replyId)}`;
  let thoughtIndex = 0;
  let i = 0;
  const tick = () => {
    if (stopped.has(replyId)) {
      reply.status = "stopped";
      emit({ assistantMessageId: replyId, kind: "stopped", text: null });
      return;
    }
    const thought = thoughts[thoughtIndex++];
    if (thought !== undefined) {
      reply.reasoning = (reply.reasoning ?? "") + thought;
      emit({ assistantMessageId: replyId, kind: "thinking", text: thought });
      setTimeout(tick, 70);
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
    if (scene === "remote-drop" && pageModelRef.get(threadId)?.kind === "remote" && i > 6) {
      // The notebook stopped mid-reply: the partial text is kept.
      reply.status = "interrupted";
      if (remote) remote.reachable = false;
      emit({ assistantMessageId: replyId, kind: "error", text: MSG_UNREACHABLE });
      return;
    }
    reply.content += w;
    emit({ assistantMessageId: replyId, kind: "token", text: w });
    setTimeout(tick, scene === "long" ? 400 : 70);
  };
  setTimeout(() => {
    if (toolUse) emit({ assistantMessageId: replyId, kind: "tool", text: JSON.stringify(toolUse) });
    if (askConnection) {
      emit({
        assistantMessageId: replyId,
        kind: "toolask",
        text: JSON.stringify({
          callId: askCallId,
          server: "files",
          tool: "list_directory",
          arguments: JSON.stringify({ path: "C:\\Users\\you\\Documents" }, null, 2),
        }),
      });
      pendingToolAsks.set(askCallId, tick);
      return;
    }
    tick();
  }, 300);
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

// ---- presets ----

const builtin = (
  id: number,
  name: string,
  systemPrompt: string,
  temperature: number,
  topP: number,
  topK: number,
  minP: number,
  repeatPenalty: number,
): Preset => ({
  id,
  name,
  builtin: true,
  systemPrompt,
  temperature,
  topP,
  topK,
  minP,
  repeatPenalty,
  maxTokens: null,
  contextSize: null,
});

const BALANCED = builtin(
  1,
  "Balanced",
  "You are a helpful assistant. Answer clearly and plainly.",
  0.7,
  0.9,
  40,
  0.05,
  1.1,
);

const PRECISE = builtin(
  2,
  "Precise",
  "You are a careful assistant. Give exact, concise answers and say so when you are not sure.",
  0.2,
  0.8,
  20,
  0.1,
  1.0,
);

const CREATIVE = builtin(
  3,
  "Creative",
  "You are an imaginative writing partner. Be vivid and surprising, and keep to what the user asked for.",
  1.0,
  0.95,
  100,
  0.05,
  1.1,
);

let presets: Preset[] = [BALANCED, PRECISE, CREATIVE];
let nextPresetId = 100;
/** Preset id per page; a page not listed uses Balanced. */
const pagePreset = new Map<number, number>();

function presetError(message: string): Promise<never> {
  // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- Tauri rejects with the AppError object
  return Promise.reject(appError("invalid", message));
}

function checkPreset(p: PresetInput): string | null {
  const name = p.name.trim();
  if (name.length < 1 || name.length > 60) return "A preset name needs 1 to 60 characters.";
  if (p.systemPrompt.length > 8000)
    return "The system prompt is too long. Keep it under 8,000 characters.";
  const range = (label: string, v: number | null, lo: number, hi: number) =>
    v !== null && !(v >= lo && v <= hi)
      ? `${label} must be between ${String(lo)} and ${String(hi)}. Change it and try again.`
      : null;
  return (
    range("Temperature", p.temperature, 0, 2) ??
    range("Top P", p.topP, 0, 1) ??
    range("Top K", p.topK, 0, 200) ??
    range("Min P", p.minP, 0, 1) ??
    range("Repeat penalty", p.repeatPenalty, 1, 2) ??
    range("Reply length", p.maxTokens, 16, 1024) ??
    range("Context size", p.contextSize, 512, 131072)
  );
}

function freePresetName(base: string): string {
  let name = base;
  for (let n = 2; presets.some((x) => x.name === name); n++) name = `${base} (${String(n)})`;
  return name;
}

function presetFor(pageId: number): Preset {
  const id = pagePreset.get(pageId);
  return presets.find((x) => x.id === id) ?? BALANCED;
}

// ---- remote engine (scenes: remote, remote-drop, remote-lan, remote-down) ----

const REMOTE_MODEL = "qwen2.5-32b-instruct-q4_k_m.gguf";
const MSG_UNREACHABLE =
  "Your remote engine isn't reachable. It may have stopped. Start it again, or switch this page to a model on this computer.";
const remoteScene = scene.startsWith("remote");
let remote: RemoteView | null = remoteScene
  ? {
      id: 1,
      label: scene === "remote-lan" ? "192.168.1.20" : "quiet-river-42.trycloudflare.com",
      model: REMOTE_MODEL,
      context: 16384,
      lanHttpWarning: scene === "remote-lan",
      reachable: scene === "remote-down" ? false : null,
    }
  : null;

const MSG_LAN_HTTP_UNCONFIRMED =
  "This engine uses plain http on your local network, so the key would travel unprotected. Confirm that you trust this network, then connect again.";

/** Like `check_remote_code`: reads the code, sends nothing. */
function checkRemoteCode(code: string): Promise<never> | { label: string; lanHttp: boolean } {
  const c = code.trim();
  if (!c.startsWith("nart1:"))
    return presetError(
      "That isn't a Nart connection code. Copy the whole line the notebook printed, including the nart1 part at the start.",
    );
  if (c.length < 20)
    return presetError(
      "That connection code is damaged. Copy the whole line the notebook printed and paste it again.",
    );
  const lan = c.includes("lan");
  return { label: lan ? "192.168.1.20" : "quiet-river-42.trycloudflare.com", lanHttp: lan };
}

function connectRemote(code: string, allowLanHttp: boolean): Promise<never> | RemoteView {
  const checked = checkRemoteCode(code);
  if (checked instanceof Promise) return checked;
  const lan = checked.lanHttp;
  if (lan && !allowLanHttp) return presetError(MSG_LAN_HTTP_UNCONFIRMED);
  remote = {
    id: 1,
    label: lan ? "192.168.1.20" : "quiet-river-42.trycloudflare.com",
    model: REMOTE_MODEL,
    context: 16384,
    lanHttpWarning: lan,
    reachable: true,
  };
  return remote;
}

// ---- connections (Settings → Connections) ----

let connections: ConnectionView[] = [];
let nextConnectionId = 1;

function quoteArgument(arg: string): string {
  return /\s/.test(arg) ? `"${arg}"` : arg;
}

function commandLineFor(command: string, args: string[]): string {
  return [command, ...args].map(quoteArgument).join(" ");
}

function connectionTool(name: string, description: string): ConnectionView["tools"][number] {
  return { name, description, enabled: true, alwaysAllowed: false };
}

function connectionViewFor(id: number, spec: ServerSpec): ConnectionView {
  return {
    id,
    name: spec.name,
    command: spec.command,
    args: [...spec.args],
    envKeys: Object.keys(spec.env),
    commandLine: commandLineFor(spec.command, spec.args),
    enabled: true,
    confirmed: false,
    status: { kind: "stopped" },
    tools: [],
    tokenEstimate: 0,
  };
}

function findConnection(id: number): ConnectionView | undefined {
  return connections.find((c) => c.id === id);
}

function emitConnectionStatus(c: ConnectionView) {
  for (const h of handlers.get("connections://status") ?? [])
    h({ event: "connections://status", id: 0, payload: { id: c.id, status: c.status } });
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function parseConnectionsMock(text: string): Promise<never> | ServerSpec[] {
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    return presetError(
      "That isn't a config Nart can read. Paste the JSON from Claude Desktop or Cursor.",
    );
  }
  if (!isRecord(data))
    return presetError(
      "That isn't a config Nart can read. Paste the JSON from Claude Desktop or Cursor.",
    );
  const servers = isRecord(data["mcpServers"]) ? data["mcpServers"] : data;
  const specs: ServerSpec[] = [];
  for (const [rawName, rawEntry] of Object.entries(servers)) {
    if (!isRecord(rawEntry))
      return presetError(
        "That isn't a config Nart can read. Paste the JSON from Claude Desktop or Cursor.",
      );
    if ("url" in rawEntry || rawEntry["type"] === "http")
      return presetError("Nart can only run local connections for now.");
    const command = rawEntry["command"];
    if (typeof command !== "string" || command.trim() === "")
      return presetError("Each connection needs a command to run.");
    const name = rawName.trim();
    if (name.length < 1 || name.length > 40)
      return presetError("Connection names need 1 to 40 characters.");
    const rawArgs = rawEntry["args"];
    const args = Array.isArray(rawArgs) ? (rawArgs as unknown[]).map((a) => String(a)) : [];
    const env: Record<string, string> = {};
    if (isRecord(rawEntry["env"])) {
      for (const [k, v] of Object.entries(rawEntry["env"])) env[k] = String(v);
    }
    specs.push({ name, command: command.trim(), args, env });
  }
  if (specs.length === 0) return presetError("That config does not list any connections.");
  return specs;
}

// ---- page model ----

/** Model per page; a page not listed uses the default model. In the
 * `missing-model` scene, page 1 uses a model whose file is gone. */
const pageModelRef = new Map<number, ModelRef>(
  scene === "missing-model"
    ? [[1, { kind: "local", modelId: 99 }]]
    : remoteScene
      ? [[1, { kind: "remote", engineId: 1, model: REMOTE_MODEL }]]
      : [],
);

function pageModelView(pageId: number): PageModel {
  const ref = pageModelRef.get(pageId);
  const fallbackModel = libraryInstalled.find((x) => x.isDefault && x.filePresent);
  const fallback = fallbackModel
    ? {
        modelId: fallbackModel.id,
        name: fallbackModel.name,
        label: `Use ${fallbackModel.name} instead`,
      }
    : null;
  const unavailable = (name: string, place: "local" | "remote"): PageModel => ({
    place,
    modelId: ref?.kind === "local" ? ref.modelId : null,
    name,
    thinks: true,
    available: false,
    message: `This page's model (${name}) isn't available.`,
    fallback,
    reachable: null,
  });
  if (ref?.kind === "remote") {
    if (!remote || remote.model !== ref.model) return unavailable(ref.model, "remote");
    const down = remote.reachable === false;
    return {
      place: "remote",
      modelId: null,
      name: ref.model,
      thinks: true,
      available: true,
      message: down ? MSG_UNREACHABLE : null,
      fallback: down ? fallback : null,
      reachable: remote.reachable,
    };
  }
  const id = ref?.modelId;
  const m =
    id === undefined
      ? libraryInstalled.find((x) => x.isDefault)
      : libraryInstalled.find((x) => x.id === id);
  if (!m) return unavailable(id === 99 ? "Llama 3.2 3B" : "a model that was removed", "local");
  if (!m.filePresent) return unavailable(m.name, "local");
  return {
    place: "local",
    modelId: id ?? null,
    name: m.name,
    thinks: true,
    available: true,
    message: null,
    fallback: null,
    reachable: null,
  };
}

/** Adds a model-switch marker under page `id`'s last message. */
function addMarker(id: number, to: string, where: "local" | "remote") {
  const t = threads.get(id);
  const last = t?.messages.at(-1);
  if (!t || !last) return;
  const markerId = nextId++;
  t.messages.push({
    message: {
      ...last.message,
      id: markerId,
      parentId: last.message.id,
      role: "system",
      content: "The model was switched here.",
      status: "complete",
    },
    siblings: { index: 0, count: 1, ids: [markerId] },
    attachments: [],
    sources: [],
    canvas: false,
    marker: { switch: "model", to, where },
  });
  t.leafId = markerId;
}

// ---- library ----

const libraryDownloadSpeed = 11.6 * 1024 * 1024;
type MockModel = Omit<LibraryEntry, "installed"> & { file: string };
function mockModel(
  id: string,
  name: string,
  blurb: string,
  sizeBytes: number,
  paramsB: number,
  badge: LibraryEntry["badge"],
  speed: number | null,
): MockModel {
  const labels = {
    runs_well: "Runs well",
    runs_slowly: "Runs, but slowly",
    too_big: "Too big for this PC",
  };
  return {
    model: {
      id,
      name,
      blurb,
      sizeBytes,
      license: "Apache-2.0",
      paramsB,
      seesPictures: false,
      addonBytes: null,
    },
    badge,
    badgeLabel: labels[badge],
    estTokensPerSec: speed,
    file: `${name.replaceAll(" ", "-")}-Q4_K_M.gguf`,
  };
}
const libraryCatalog: MockModel[] = [
  mockModel(
    "qwen3.5-0.8b-q4km",
    "Qwen3.5 0.8B",
    "The smallest and quickest. Good for a first try on an older computer, short notes and simple questions.",
    532517120,
    0.8,
    "runs_well",
    142,
  ),
  mockModel(
    "qwen3.5-2b-q4km",
    "Qwen3.5 2B",
    "A smaller, faster model for computers with less memory. Fine for short notes and simple questions.",
    1280835840,
    2,
    "runs_well",
    62,
  ),
  mockModel(
    "qwen3.5-4b-q4km",
    "Qwen3.5 4B",
    "A well-rounded everyday model. Writes, summarizes and answers questions well on most computers.",
    2740937888,
    4,
    "runs_well",
    31.2,
  ),
  mockModel(
    "qwen3.5-9b-q4km",
    "Qwen3.5 9B",
    "A stronger model for longer writing and harder questions. Wants a computer with plenty of memory.",
    5680522464,
    9,
    "runs_slowly",
    13.9,
  ),
  mockModel(
    "phi-4-q4km",
    "Phi-4 14B",
    "A different family from Microsoft, strong at reasoning and careful, step-by-step answers. Wants a computer with plenty of memory.",
    8890306112,
    14.7,
    "too_big",
    null,
  ),
  mockModel(
    "qwen3.5-27b-q4km",
    "Qwen3.5 27B",
    "The most capable model here. Needs a powerful computer with a lot of memory, and it writes slowly on most.",
    16740812704,
    27,
    "too_big",
    null,
  ),
];
let libraryInstalled: InstalledView[] = [
  {
    id: 1,
    name: "Qwen3.5 4B",
    file: "Qwen3.5-4B-Q4_K_M.gguf",
    repo: "unsloth/Qwen3.5-4B-GGUF",
    quant: "Q4_K_M",
    sizeBytes: 2740937888,
    license: "Apache-2.0",
    installedAt: now - 9 * day,
    lastUsed: now - 2 * hour,
    isDefault: true,
    filePresent: true,
    seesPictures: false,
    addonReady: false,
    addonBytes: null,
  },
  {
    id: 2,
    name: "Qwen3.5 2B",
    file: "Qwen3.5-2B-Q4_K_M.gguf",
    repo: "unsloth/Qwen3.5-2B-GGUF",
    quant: "Q4_K_M",
    sizeBytes: 1280835840,
    license: "Apache-2.0",
    installedAt: now - 9 * day,
    lastUsed: null,
    isDefault: false,
    filePresent: true,
    seesPictures: false,
    addonReady: false,
    addonBytes: null,
  },
];
let libraryNextId = 3;
let libraryDir = "C:/Users/me/AppData/Local/localchat/models";
let libraryDl: ReturnType<typeof setTimeout> | undefined;

function libraryView(): LibraryView {
  return {
    catalog: libraryCatalog.map(({ file, ...e }) => ({
      ...e,
      installed: libraryInstalled.some((m) => m.file === file),
    })),
    installed: libraryInstalled,
    modelDir: libraryDir,
  };
}

function emitLibraryDownload(
  modelId: string,
  downloaded: number,
  total: number,
  state: string,
): void {
  const payload = {
    modelId,
    downloaded,
    total,
    bytesPerSec: state === "running" ? libraryDownloadSpeed : 0,
    state,
    message: null,
  };
  for (const h of handlers.get("setup://download") ?? [])
    h({ event: "setup://download", id: 0, payload });
}

function downloadLibraryModel(modelId: string): Promise<never> | null {
  const entry = libraryCatalog.find((m) => m.model.id === modelId);
  if (!entry) return presetError("That model is not in the list.");
  const total = entry.model.sizeBytes;
  let done = 0;
  const step = () => {
    done = Math.min(total, done + total / 40);
    emitLibraryDownload(modelId, done, total, "running");
    if (params.get("hold") === "1") return;
    if (done >= total) {
      libraryInstalled = [
        ...libraryInstalled,
        {
          id: libraryNextId++,
          name: entry.model.name,
          file: entry.file,
          repo: "unsloth/mock",
          quant: "Q4_K_M",
          sizeBytes: total,
          license: "Apache-2.0",
          installedAt: Date.now(),
          lastUsed: null,
          isDefault: false,
          filePresent: true,
          seesPictures: false,
          addonReady: false,
          addonBytes: null,
        },
      ];
      emitLibraryDownload(modelId, total, total, "done");
      return;
    }
    libraryDl = setTimeout(step, 120);
  };
  clearTimeout(libraryDl);
  libraryDl = setTimeout(step, 200);
  return null;
}

// ---- compare (scenes: compare, compare-loading, compare-fail, compare-voted, compare-one-model) ----
//
// Open Compare from the sidebar. "compare" streams a new comparison
// normally; "compare-loading" holds B at "Loading the second model";
// "compare-fail" stops B with a reason partway; "compare-voted" lists a
// voted comparison first (open it for the names); "compare-one-model" has
// one usable model (the second's file is missing).

const compareScene = scene.startsWith("compare");

function compareModel(id: number, name: string, isDefault: boolean, present = true): InstalledView {
  return {
    id,
    name,
    file: `${name.replaceAll(" ", "-")}-Q4_K_M.gguf`,
    repo: `someone/${name.replaceAll(" ", "-")}-GGUF`,
    quant: "Q4_K_M",
    sizeBytes: 2_400_000_000,
    license: "Apache-2.0",
    installedAt: now - 9 * day,
    lastUsed: null,
    isDefault,
    filePresent: present,
    seesPictures: false,
    addonReady: false,
    addonBytes: null,
  };
}

if (compareScene) {
  libraryInstalled =
    scene === "compare-one-model"
      ? [
          compareModel(11, "Zephyr Quill 7B", true),
          compareModel(12, "Orchid Lantern 3B", false, false),
        ]
      : [
          compareModel(11, "Zephyr Quill 7B", true),
          compareModel(12, "Orchid Lantern 3B", false),
          compareModel(13, "Basalt Finch 1B", false),
        ];
}

type MockCompare = CompareView & { nameA: string; nameB: string; createdAt: number };

const TIDES_A = `The sea is pulled by the moon. The moon's gravity tugs on the ocean a little, so the water on the side of Earth facing the moon bulges out. That bulge is a **high tide**.

There is a second bulge on the far side of Earth too, so most beaches get two high tides and two low tides every day.`;
const TIDES_B = `Imagine the moon has a very gentle magnet for water. As Earth spins, your beach passes under that pull and the water climbs up the sand, then slides back as you turn away.

- High tide: the water comes up.
- Low tide: it goes back out.

The sun pulls a little too, which is why some tides are bigger than others.`;
const HAIKU_A = `Rain on the tin roof,
a thousand small fingers drum,
the kettle answers.`;
const HAIKU_B = `Tin roof, steady rain:
the house becomes a soft drum
and I fall asleep.`;

function seedCompare(
  id: number,
  prompt: string,
  ageHours: number,
  patch: Partial<MockCompare>,
): MockCompare {
  return {
    id,
    prompt,
    answerA: "",
    answerB: "",
    statusA: "done",
    statusB: "done",
    canVote: false,
    reveal: null,
    nameA: "Zephyr Quill 7B",
    nameB: "Orchid Lantern 3B",
    createdAt: now - ageHours * hour,
    ...patch,
  };
}

let compares: MockCompare[] = compareScene
  ? [
      seedCompare(3, "Explain tides to a ten year old", scene === "compare-voted" ? 30 : 1, {
        answerA: TIDES_A,
        answerB: TIDES_B,
        canVote: true,
        nameA: "Orchid Lantern 3B",
        nameB: "Zephyr Quill 7B",
      }),
      seedCompare(
        2,
        "Write a haiku about rain on a tin roof",
        scene === "compare-voted" ? 0.1 : 26,
        {
          answerA: HAIKU_A,
          answerB: HAIKU_B,
          reveal: { nameA: "Zephyr Quill 7B", nameB: "Basalt Finch 1B", verdict: "b" },
          nameB: "Basalt Finch 1B",
        },
      ),
      seedCompare(1, "Plan three slow days in Lisbon for someone who hates crowds", 75, {
        answerA:
          "Stay in Graça rather than Baixa. Mornings at the Jardim do Torel, a long lunch in Campo de Ourique, and the tram before nine.",
        answerB: "Start with the viewpoints early in the day, before the",
        statusB: "failed",
        nameB: "Basalt Finch 1B",
      }),
    ]
  : [];
let compareNextId = 10;
let compareRunning: number | null = null;
let compareStop = false;

const COMPARE_STREAM_A =
  "Sourdough starts with flour and water left to sit. Wild yeast and bacteria from the flour wake up, eat the sugars, and make gas and acid. Feed it every day for about a week and it becomes strong enough to raise bread.";
const COMPARE_STREAM_B =
  "Think of a starter as a small pet made of flour. You mix flour and water, wait, and feed it. After five to seven days of feeding it bubbles reliably, smells pleasantly sour, and doubles within a few hours. Then it is ready.";

function emitCompare(payload: CompareStream) {
  for (const h of handlers.get("compare://stream") ?? [])
    h({ event: "compare://stream", id: 0, payload });
}

function compareSummary(c: MockCompare): CompareSummary {
  return {
    id: c.id,
    prompt: c.prompt.slice(0, 120),
    createdAt: c.createdAt,
    voted: c.reveal !== null,
    reveal: c.reveal,
  };
}

/** What `get_compare` returns: no names before the vote. */
function compareView(c: MockCompare): CompareView {
  return {
    id: c.id,
    prompt: c.prompt,
    answerA: c.answerA,
    answerB: c.answerB,
    statusA: c.statusA,
    statusB: c.statusB,
    canVote: c.reveal === null && c.statusA === "done" && c.statusB === "done",
    reveal: c.reveal,
  };
}

/** Writes the unfinished sides of `c`, A then B, like the run service. */
function runCompare(c: MockCompare) {
  const sides = (["a", "b"] as const).filter((s) =>
    s === "a" ? c.statusA !== "done" : c.statusB !== "done",
  );
  compareRunning = c.id;
  compareStop = false;
  if (sides.includes("a")) c.statusA = "pending";
  if (sides.includes("b")) c.statusB = "pending";
  const end = () => {
    compareRunning = null;
  };
  const fail = (side: "a" | "b", text: string) => {
    if (side === "a") c.statusA = "failed";
    else c.statusB = "failed";
    emitCompare({ session: c.id, side, kind: "error", text });
    end();
  };
  const runSide = (i: number) => {
    const side = sides[i];
    if (side === undefined) {
      end();
      return;
    }
    const full = side === "a" ? COMPARE_STREAM_A : COMPARE_STREAM_B;
    const words = full.split(/(?= )/);
    const begin = () => {
      if (compareStop) {
        fail(side, "Stopped. The answer so far is kept.");
        return;
      }
      if (side === "a") {
        c.statusA = "running";
        c.answerA = "";
      } else {
        c.statusB = "running";
        c.answerB = "";
      }
      let w = 0;
      const tick = () => {
        if (compareStop) {
          fail(side, "Stopped. The answer so far is kept.");
          return;
        }
        if (scene === "compare-fail" && side === "b" && w > 14) {
          fail(side, "The model stopped while writing this answer. Try again.");
          return;
        }
        const word = words[w++];
        if (word === undefined) {
          if (side === "a") c.statusA = "done";
          else c.statusB = "done";
          emitCompare({ session: c.id, side, kind: "done", text: null });
          runSide(i + 1);
          return;
        }
        if (side === "a") c.answerA += word;
        else c.answerB += word;
        emitCompare({ session: c.id, side, kind: "token", text: word });
        setTimeout(tick, 60);
      };
      setTimeout(tick, 200);
    };
    // The model loads before each side but the first after a start.
    if (i > 0 || sides.length === 1) {
      emitCompare({ session: c.id, side, kind: "loading", text: null });
      setTimeout(begin, scene === "compare-loading" ? 600_000 : 1500);
    } else {
      begin();
    }
  };
  setTimeout(() => {
    runSide(0);
  }, 120);
}

function startCompare(prompt: string, one: number, two: number): Promise<never> | number {
  if (compareRunning !== null) return presetError("A comparison is already running.");
  const p = prompt.trim();
  if (p === "") return presetError("Type a question to compare the answers to.");
  if (one === two) return presetError("Pick two different models to compare.");
  const m1 = libraryInstalled.find((m) => m.id === one);
  const m2 = libraryInstalled.find((m) => m.id === two);
  if (!m1 || !m2 || !m1.filePresent || !m2.filePresent)
    return presetError(
      "One of the two models isn't available now. Check Settings, under Models, then try again.",
    );
  const swap = Math.random() < 0.5;
  const c: MockCompare = {
    id: compareNextId++,
    prompt: p,
    answerA: "",
    answerB: "",
    statusA: "pending",
    statusB: "pending",
    canVote: false,
    reveal: null,
    nameA: swap ? m2.name : m1.name,
    nameB: swap ? m1.name : m2.name,
    createdAt: Date.now(),
  };
  compares = [c, ...compares];
  runCompare(c);
  return c.id;
}

function voteCompare(id: number, verdict: Verdict): Promise<never> | MockCompare["reveal"] {
  const c = compares.find((x) => x.id === id);
  if (!c) return presetError("That item no longer exists.");
  if (c.reveal !== null) return presetError("This comparison already has a vote.");
  if (c.statusA !== "done" || c.statusB !== "done")
    return presetError("Both answers have to finish before you can vote.");
  c.reveal = { nameA: c.nameA, nameB: c.nameB, verdict };
  return c.reveal;
}

function keepChatting(id: number, side: "a" | "b"): Promise<never> | number {
  const c = compares.find((x) => x.id === id);
  if (!c?.reveal)
    return presetError(
      "Pick the better answer first. Then you can keep chatting with either model.",
    );
  const pageId = nextId++;
  const title = c.prompt.slice(0, 60);
  pages = [page(pageId, title, Date.now()), ...pages];
  const userId = nextId++;
  const replyId = nextId++;
  const user = m(userId, "user", c.prompt, null);
  const reply = m(replyId, "assistant", side === "a" ? c.answerA : c.answerB, userId);
  user.conversationId = pageId;
  reply.conversationId = pageId;
  threads.set(pageId, {
    ...emptyThread(pageId),
    title,
    leafId: replyId,
    messages: [tm(user), tm(reply)],
  });
  return pageId;
}

// ---- Hugging Face ----

const hfRevision = "9217f5db79a29953eb74d5343926648285ec7e67";
const hfSha = "8e0ae26000627ed62de0e78e41860af70094558b9d2913385c842a6aa06cf3fc";
const hfRepos: HfRepo[] = [
  {
    repo: "Qwen/Qwen2.5-0.5B-Instruct-GGUF",
    downloads: 671432,
    likes: 165,
    license: "apache-2.0",
    licenseNote: null,
  },
  {
    repo: "bartowski/Mystery-Merge-GGUF",
    downloads: 1204,
    likes: 3,
    license: null,
    licenseNote:
      "This model does not say what its license allows. Read its page on Hugging Face before you use it for anything beyond trying it out.",
  },
  {
    repo: "someone/Custom-License-7B-GGUF",
    downloads: 58000,
    likes: 41,
    license: "other",
    licenseNote:
      "This model uses a custom license. Read it on Hugging Face before you use the model.",
  },
];

function hfOffline(): Promise<never> | null {
  if (params.get("hf") !== "offline") return null;
  // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- Tauri rejects with the AppError object
  return Promise.reject(
    appError(
      "network",
      "Could not reach huggingface.co. Check the internet connection and try again.",
    ),
  );
}

function hfFiles(repo: string): HfFiles {
  const unknown = repo.includes("Mystery");
  const file = (
    name: string,
    size: number,
    quant: string,
    params: number | null,
    badge: HfFiles["files"][number]["badge"],
  ): HfFiles["files"][number] => ({
    file: name,
    size,
    quant,
    sha256: hfSha,
    paramsB: params,
    badge,
    badgeLabel:
      badge === null
        ? "Fit unknown"
        : badge === "runs_well"
          ? "Runs well"
          : badge === "runs_slowly"
            ? "Runs, but slowly"
            : "Too big for this PC",
    estTokensPerSec: null,
  });
  const licenseNote = hfRepos.find((r) => r.repo === repo)?.licenseNote ?? null;
  return {
    repo,
    revision: hfRevision,
    license: hfRepos.find((r) => r.repo === repo)?.license ?? null,
    licenseNote,
    files: unknown
      ? [file("mystery-merge-Q4_K_M.gguf", 4_100_000_000, "Q4_K_M", null, null)]
      : [
          file("model-0.5b-q4_k_m.gguf", 397_000_000, "q4_k_m", 0.5, "runs_well"),
          file("model-0.5b-q8_0.gguf", 531_000_000, "q8_0", 0.5, "runs_well"),
          file("model-0.5b-fp16.gguf", 1_266_000_000, "fp16", 0.5, "runs_well"),
        ],
    notes: unknown
      ? []
      : ["2 split files were left out. This app can only use a model that is a single file."],
  };
}

function hfDownload(repo: string, file: string, revision: string): Promise<never> | null {
  if (!/^[0-9a-f]{40}$/.test(revision))
    return presetError(
      "That version of the model is not valid. Open the model again and pick the file from the list.",
    );
  if (!/^[A-Za-z0-9._+-]+\.gguf$/i.test(file) || file.includes(".."))
    return presetError(
      "That file name is not one this app will save. Pick another file from the list.",
    );
  const modelId = `hf:${repo}/${file}`;
  const total = 397_000_000;
  let done = 0;
  const step = () => {
    done = Math.min(total, done + total / 40);
    emitLibraryDownload(modelId, done, total, "running");
    if (params.get("hold") === "1") return;
    if (done >= total) {
      libraryInstalled = [
        ...libraryInstalled,
        {
          id: libraryNextId++,
          name: file.replace(/\.gguf$/i, ""),
          file,
          repo,
          quant: null,
          sizeBytes: total,
          license: hfRepos.find((r) => r.repo === repo)?.license ?? null,
          installedAt: Date.now(),
          lastUsed: null,
          isDefault: false,
          filePresent: true,
          seesPictures: false,
          addonReady: false,
          addonBytes: null,
        },
      ];
      emitLibraryDownload(modelId, total, total, "done");
      return;
    }
    libraryDl = setTimeout(step, 120);
  };
  clearTimeout(libraryDl);
  libraryDl = setTimeout(step, 200);
  return null;
}

// ---- about you ----

const ABOUT_MAX_FACTS = 25;
const ABOUT_MAX_CHARS = 160;
let aboutEnabled = true;
let aboutFacts: AboutView["facts"] = [];
let aboutNextId = 1;

function aboutView(): AboutView {
  return {
    enabled: aboutEnabled,
    facts: aboutFacts,
    maxFacts: ABOUT_MAX_FACTS,
    maxChars: ABOUT_MAX_CHARS,
  };
}

function aboutText(raw: string): string {
  return raw.trim();
}

// ---- settings ----

const themeParam = params.get("theme");
const settings = {
  theme: themeParam === "dark" || themeParam === "light" ? themeParam : "system",
  textSize: "medium",
  readingWidth: "medium",
  updateChecks: false,
  showAdvanced: params.get("advanced") === "1",
  toolsEnabled: true,
  contextOverride: null as number | null,
  voiceInputDevice: "",
  voiceReadVoice: "",
  voiceReadRate: 1.0,
};

let summon: { shortcut: string; active: boolean } = {
  shortcut: "Alt+Shift+Space",
  active: true,
};

/** What the update scenes offer. */
// ---- faster engine (scenes: nvidia, nvidia-failed) ----
let fasterInstalled = scene === "nvidia-failed";
let fasterFailed = scene === "nvidia-failed";
function fasterEngine() {
  return {
    available: scene.startsWith("nvidia"),
    installed: fasterInstalled,
    downloading: false,
    sizeBytes: 708_924_451,
    failed: fasterFailed,
    running: false,
  };
}

// ---- project folder index and the search model ----

const searchModelSize = 639_150_592;
let searchModelInstalled = false;
let searchModelDownloading = false;
let searchModelDownloaded = 0;
let searchModelTimer: ReturnType<typeof setTimeout> | undefined;
const indexStates = new Map<number, IndexStatus>();

function emitRagProgress(status: IndexStatus) {
  indexStates.set(status.projectId, status);
  for (const h of handlers.get("rag://progress") ?? [])
    h({ event: "rag://progress", id: 0, payload: status });
}

function emptyStatus(projectId: ProjectId): IndexStatus {
  return {
    projectId,
    running: false,
    filesDone: 0,
    filesTotal: 0,
    indexedFiles: 0,
    skippedFiles: 0,
    leftOut: 0,
    chunks: 0,
    vectors: 0,
    indexedAt: null,
    problem: null,
  };
}

function projectIndexStatus(id: ProjectId): IndexStatus {
  const project = projects.find((p) => p.id === id);
  if (!project?.folder) return emptyStatus(id);
  return (
    indexStates.get(id) ?? {
      projectId: id,
      running: false,
      filesDone: 12,
      filesTotal: 12,
      indexedFiles: 12,
      skippedFiles: 1,
      leftOut: 0,
      chunks: 80,
      vectors: 80,
      indexedAt: Math.floor(now / 1000),
      problem: null,
    }
  );
}

function runIndex(id: ProjectId) {
  const project = projects.find((p) => p.id === id);
  if (!project?.folder) return;
  const base = emptyStatus(id);
  emitRagProgress({ ...base, running: true, filesDone: 6, filesTotal: 12 });
  setTimeout(() => {
    emitRagProgress({
      ...base,
      running: true,
      filesDone: 12,
      filesTotal: 12,
      chunks: 40,
      vectors: 40,
    });
  }, 250);
  setTimeout(() => {
    const indexedAt = Math.floor(Date.now() / 1000);
    project.indexedAt = indexedAt;
    emitRagProgress({
      ...base,
      running: false,
      filesDone: 12,
      filesTotal: 12,
      indexedFiles: 12,
      skippedFiles: 1,
      chunks: 80,
      vectors: 80,
      indexedAt,
    });
  }, 550);
}

function emitSearchModelDownload(payload: SearchModelDownload) {
  for (const h of handlers.get("rag://search-model-download") ?? [])
    h({ event: "rag://search-model-download", id: 0, payload });
}

function startSearchModelDownload() {
  clearTimeout(searchModelTimer);
  searchModelDownloading = true;
  searchModelDownloaded = 0;
  const total = searchModelSize;
  let step = 0;
  const tick = () => {
    step++;
    searchModelDownloaded = Math.min(total, Math.round((total * step) / 6));
    if (step < 6) {
      emitSearchModelDownload({
        downloaded: searchModelDownloaded,
        total,
        bytesPerSec: 11_000_000,
        state: "running",
        message: null,
      });
      searchModelTimer = setTimeout(tick, 250);
      return;
    }
    searchModelInstalled = true;
    searchModelDownloading = false;
    emitSearchModelDownload({
      downloaded: total,
      total,
      bytesPerSec: 0,
      state: "done",
      message: null,
    });
  };
  tick();
}

const MOCK_UPDATE = {
  version: "0.2.0",
  notes:
    "Faster first run on older laptops.\nThe model picker remembers your last choice.\nFixes a crash when a page title was very long.",
  date: "2026-12-20T10:00:00Z",
};

function netLog() {
  if (params.get("log") === "empty") return [];
  const row = (minsAgo: number, host: string, purpose: string, status = 200) => ({
    at: now - minsAgo * 60_000,
    host,
    purpose,
    method: "GET",
    bytesIn: 2_740_937_888,
    bytesOut: 0,
    status,
  });
  return [
    row(21, "cas-bridge.xethub.hf.co", "Downloading a model"),
    row(21.2, "huggingface.co", "Downloading a model", 302),
    row(26 * 60 + 14, "huggingface.co", "Searching Hugging Face for models"),
    row(26 * 60 + 15, "github.com", "Checking for an update", 0),
    row(9 * 24 * 60, "github.com", "Checking for an update"),
  ];
}

const PICTURE_1X1 =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

function attachmentPicture(): string {
  return PICTURE_1X1;
}

const clone = <T>(v: T): T => structuredClone(v);
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

// ---- first run (scenes: setup, setup-error, setup-blocked, setup-cpu, keymissing) ----

const setupScene = scene.startsWith("setup");
let setupDone = false;
const MODEL_SIZE = 2740937888;
let dlTimer: ReturnType<typeof setTimeout> | undefined;
let dlBytes = Number(params.get("dl") ?? "0");

function emitSetup(payload: Record<string, unknown>) {
  for (const h of handlers.get("setup://download") ?? [])
    h({ event: "setup://download", id: 0, payload });
}

/** The network door's live count; the status line reads it. */
function emitNet(active: number) {
  const payload = {
    active,
    host: "huggingface.co",
    purpose: active > 0 ? "Downloading a model" : null,
  };
  for (const h of handlers.get("net://activity") ?? [])
    h({ event: "net://activity", id: 0, payload });
}

function emitUpdateProgress(downloaded: number, total: number) {
  for (const h of handlers.get("update://progress") ?? [])
    h({ event: "update://progress", id: 0, payload: { downloaded, total } });
}

function setupEvent(state: string, extra: Record<string, unknown> = {}) {
  emitNet(state === "running" ? 1 : 0);
  emitSetup({
    modelId: "qwen3.5-4b-q4km",
    downloaded: dlBytes,
    total: MODEL_SIZE,
    bytesPerSec: state === "running" ? 11.6 * 1024 * 1024 : 0,
    state,
    message: null,
    ...extra,
  });
}

function startDownload() {
  if (scene === "setup-error") {
    setTimeout(() => {
      setupEvent("error", {
        message:
          "There is not enough free space on this drive. Qwen3.5 4B needs about 2.6 GB of free space and this drive has 1.4 GB. Free up some space, then try again.",
      });
    }, 300);
    return;
  }
  const step = () => {
    dlBytes = Math.min(MODEL_SIZE, dlBytes + 9_000_000);
    setupEvent("running");
    if (params.get("hold") === "1") return;
    if (dlBytes >= MODEL_SIZE) {
      setupDone = true;
      setupEvent("done");
      return;
    }
    dlTimer = setTimeout(step, 120);
  };
  dlTimer = setTimeout(step, 200);
}

// Passphrase mode: the scene "locked" starts locked; any passphrase except
// "wrong" opens it (so the unlock screen's retry can be seen).
let locked = scene === "locked";
let passphraseOn = scene === "locked";

function passphraseInvoke(
  cmd: string,
  args: Record<string, unknown>,
): { handled: boolean; value?: unknown; reject?: unknown } {
  const wrong = () => ({
    handled: true,
    reject: appError("invalid", "That passphrase didn't open your notebook. Try again."),
  });
  switch (cmd) {
    case "app_status":
      return locked
        ? { handled: true, value: { kind: "locked", message: null } }
        : { handled: false };
    case "key_mode":
      return { handled: true, value: { passphrase: passphraseOn } };
    case "unlock":
      if (args["passphrase"] === "wrong") return wrong();
      locked = false;
      return { handled: true, value: null };
    case "set_passphrase":
      passphraseOn = true;
      return { handled: true, value: null };
    case "remove_passphrase":
      if (args["current"] === "wrong") return wrong();
      passphraseOn = false;
      return { handled: true, value: null };
    default:
      return { handled: false };
  }
}

function setupInvoke(cmd: string): { handled: boolean; value?: unknown; reject?: unknown } {
  switch (cmd) {
    case "app_status":
      if (scene === "keymissing")
        return { handled: true, value: { kind: "key_missing", message: null } };
      return {
        handled: true,
        value: { kind: setupScene && !setupDone ? "needs_setup" : "ready", message: null },
      };
    case "hardware_report":
      return {
        handled: true,
        value: {
          summary:
            "Your PC has an NVIDIA GeForce RTX 3050 Laptop GPU with 4 GB of graphics memory, which is good for small and medium models.",
          recommendation: {
            modelId: "qwen3.5-4b-q4km",
            reason:
              "Qwen3.5 4B fits this PC's memory and free space and gives the best answers it can run well.",
          },
          recommended: {
            id: "qwen3.5-4b-q4km",
            name: "Qwen3.5 4B",
            blurb:
              "A well-rounded everyday model. Writes, summarizes and answers questions well on most computers.",
            sizeBytes: MODEL_SIZE,
            license: "Apache-2.0",
            paramsB: 4,
          },
          alternatives: [
            {
              id: "qwen3.5-2b-q4km",
              name: "Qwen3.5 2B",
              blurb:
                "A smaller, faster model for computers with less memory. Fine for short notes and simple questions.",
              sizeBytes: 1280835840,
              license: "Apache-2.0",
              paramsB: 2,
            },
          ],
          freeDiskBytes: 180 * 1024 ** 3,
        },
      };
    case "start_model_download":
      startDownload();
      return { handled: true, value: null };
    case "cancel_model_download":
      clearTimeout(dlTimer);
      setTimeout(() => {
        setupEvent("paused");
      }, 150);
      return { handled: true, value: null };
    case "faster_engine_status":
      return { handled: true, value: fasterEngine() };
    case "cancel_faster_engine_download":
      return { handled: true, value: null };
    case "remove_faster_engine":
      fasterInstalled = false;
      return { handled: true, value: fasterEngine() };
    case "retry_faster_engine":
      fasterFailed = false;
      return { handled: true, value: fasterEngine() };
    case "get_update_checks":
      return { handled: true, value: false };
    case "set_update_checks":
    case "cancel_calibration":
    case "retry_engine":
    case "reset_after_key_loss":
      return { handled: true, value: null };
    case "engine_status":
      return {
        handled: true,
        value: {
          phase: scene === "setup-blocked" ? "failed" : "ready",
          message:
            scene === "setup-cpu" ? "Running on the processor. Replies will be slower." : null,
          cpuOnly: scene === "setup-cpu",
          blocked: scene === "setup-blocked",
        },
      };
    default:
      return { handled: false };
  }
}

export async function invoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  await wait(scene === "loading" && cmd === "get_thread" ? 60_000 : 40);
  if (cmd === "run_calibration") {
    await wait(params.get("hold") === "1" ? 600_000 : 2500);
    if (scene === "setup-blocked")
      // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- Tauri rejects with the AppError object
      return Promise.reject(
        appError(
          "engine_blocked",
          "Nart could not start the part of the app that runs models. Antivirus software may have moved or blocked it. Open your antivirus, restore or allow the file named llama-server from the Nart folder, then try again. If that does not help, reinstall Nart.",
        ),
      );
    setupDone = true;
    return {
      tokensPerSec: scene === "setup-cpu" ? 9.4 : 31.2,
      tokens: 64,
      millis: 2400,
      cpuOnly: scene === "setup-cpu",
    } as T;
  }
  const pp = passphraseInvoke(cmd, args);
  if (pp.handled) {
    if (pp.reject !== undefined) {
      // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- Tauri rejects with the AppError object
      return Promise.reject(pp.reject);
    }
    return pp.value as T;
  }
  const s = setupInvoke(cmd);
  if (s.handled) return s.value as T;
  switch (cmd) {
    case "download_faster_engine": {
      const total = 708_924_451;
      let downloaded = 0;
      await new Promise<void>((resolve) => {
        const tick = () => {
          downloaded = Math.min(total, downloaded + 35_000_000);
          for (const h of handlers.get("engine://download") ?? [])
            h({ event: "engine://download", id: 0, payload: { downloaded, total } });
          if (downloaded < total) setTimeout(tick, 200);
          else resolve();
        };
        tick();
      });
      fasterInstalled = true;
      return fasterEngine() as T;
    }
    case "about_view":
      return clone(aboutView()) as T;
    case "add_about_fact": {
      const text = aboutText(args["text"] as string);
      if (text === "") return presetError("Type a fact to save.");
      if (aboutFacts.length >= ABOUT_MAX_FACTS)
        return presetError("You have saved the most facts there is room for.");
      if (text.length > ABOUT_MAX_CHARS)
        return presetError("That fact is too long. Keep it shorter and try again.");
      aboutFacts = [...aboutFacts, { id: aboutNextId++, text, createdAt: Date.now() }];
      return clone(aboutView()) as T;
    }
    case "update_about_fact": {
      const id = args["id"] as number;
      const text = aboutText(args["text"] as string);
      if (!aboutFacts.some((x) => x.id === id)) return presetError("That fact no longer exists.");
      if (text === "") return presetError("Type a fact to save.");
      if (text.length > ABOUT_MAX_CHARS)
        return presetError("That fact is too long. Keep it shorter and try again.");
      aboutFacts = aboutFacts.map((x) => (x.id === id ? { ...x, text } : x));
      return clone(aboutView()) as T;
    }
    case "delete_about_fact": {
      const id = args["id"] as number;
      aboutFacts = aboutFacts.filter((x) => x.id !== id);
      return clone(aboutView()) as T;
    }
    case "set_about_enabled":
      aboutEnabled = args["on"] as boolean;
      return clone(aboutView()) as T;
    case "get_settings":
      return clone(settings) as T;
    case "summon_status":
      return clone(summon) as T;
    case "set_summon_shortcut": {
      const shortcut = args["shortcut"] as string;
      summon = { shortcut, active: shortcut !== "" };
      return clone(summon) as T;
    }
    case "update_settings": {
      const patch = args["patch"] as Record<string, unknown>;
      for (const [k, v] of Object.entries(patch)) {
        if (v === null) continue;
        if (k === "contextOverride") settings.contextOverride = v === 0 ? null : (v as number);
        else (settings as Record<string, unknown>)[k] = v;
      }
      return clone(settings) as T;
    }
    case "available_update": {
      const has = scene === "update-available" || scene === "update-installing";
      return clone(has ? MOCK_UPDATE : null) as T;
    }
    case "check_for_update": {
      await wait(900);
      if (scene === "update-fail")
        // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- Tauri rejects with the AppError object
        return Promise.reject(
          appError("network", "Nart could not check for updates right now. Try again later."),
        );
      if (scene === "update-none") return null as T;
      return clone(MOCK_UPDATE) as T;
    }
    case "install_update": {
      const total = 26_400_000;
      const step = 1_800_000;
      const stuck = scene === "update-installing";
      const cap = Math.floor(total * 0.6);
      return new Promise<T>((resolve) => {
        let downloaded = 0;
        const tick = () => {
          if (stuck && downloaded >= cap) {
            emitUpdateProgress(cap, total);
            setTimeout(tick, 200);
            return;
          }
          downloaded = Math.min(total, downloaded + step);
          if (stuck) downloaded = Math.min(downloaded, cap);
          emitUpdateProgress(downloaded, total);
          if (!stuck && downloaded >= total) {
            resolve(null as unknown as T);
            return;
          }
          setTimeout(tick, 200);
        };
        setTimeout(tick, 200);
      });
    }
    case "library_view":
      return clone(libraryView()) as T;
    case "download_library_model": {
      const refused = downloadLibraryModel(args["modelId"] as string);
      return (refused ?? null) as T;
    }
    case "hf_search": {
      const offline = hfOffline();
      if (offline) return offline;
      const q = (args["query"] as string).trim().slice(0, 100).toLowerCase();
      if (q === "") return presetError("Type a model name or a word to search for.");
      return clone(
        hfRepos.filter((r) => r.repo.toLowerCase().includes(q) || "gguf".includes(q)),
      ) as T;
    }
    case "hf_files": {
      const offline = hfOffline();
      if (offline) return offline;
      const repo = args["repo"] as string;
      if (!hfRepos.some((r) => r.repo === repo))
        return presetError(
          "Hugging Face does not have that model or file. Check the name and try again.",
        );
      return clone(hfFiles(repo)) as T;
    }
    case "hf_download": {
      const refused = hfDownload(
        args["repo"] as string,
        args["file"] as string,
        args["revision"] as string,
      );
      return (refused ?? null) as T;
    }
    case "delete_model": {
      const m = libraryInstalled.find((x) => x.id === (args["id"] as number));
      if (!m) return presetError("That item no longer exists.");
      if (m.isDefault)
        return presetError(
          "This is your default model. Choose another default first, then delete this one.",
        );
      libraryInstalled = libraryInstalled.filter((x) => x.id !== m.id);
      return null as T;
    }
    case "set_default_model": {
      const id = args["id"] as number;
      if (!libraryInstalled.some((x) => x.id === id))
        return presetError("That model is not installed.");
      libraryInstalled = libraryInstalled.map((x) => ({ ...x, isDefault: x.id === id }));
      return null as T;
    }
    case "set_model_dir": {
      const path = args["path"] as string;
      if (path.startsWith("\\\\") || path.startsWith("//"))
        return presetError(
          "The model folder must be on this computer. Choose a folder on one of its drives, not a network location.",
        );
      libraryDir = path;
      return path as T;
    }
    case "list_presets":
      return clone(presets) as T;
    case "save_preset": {
      const p = args["p"] as PresetInput;
      const bad = checkPreset(p);
      if (bad) return presetError(bad);
      const name = p.name.trim();
      const existing = p.id === null ? undefined : presets.find((x) => x.id === p.id);
      if (existing?.builtin)
        return presetError("Built-in presets can't be changed. Duplicate it to make your own.");
      if (presets.some((x) => x.name === name && x.id !== p.id))
        return presetError("A preset with that name already exists. Pick another name.");
      const saved: Preset = { ...p, name, id: existing?.id ?? nextPresetId++, builtin: false };
      presets = existing
        ? presets.map((x) => (x.id === saved.id ? saved : x))
        : [...presets, saved];
      return clone(saved) as T;
    }
    case "duplicate_preset": {
      const src = presets.find((x) => x.id === (args["id"] as number));
      if (!src) return presetError("That item no longer exists.");
      const copy: Preset = {
        ...src,
        id: nextPresetId++,
        builtin: false,
        name: freePresetName(`${src.name} copy`),
      };
      presets = [...presets, copy];
      return clone(copy) as T;
    }
    case "delete_preset": {
      const id = args["id"] as number;
      const p = presets.find((x) => x.id === id);
      if (p?.builtin)
        return presetError("Built-in presets can't be changed. Duplicate it to make your own.");
      const using = [...pagePreset.values()].filter((v) => v === id).length;
      if (using > 0)
        return presetError(
          `${using === 1 ? "One page uses" : `${String(using)} pages use`} this preset. Switch ${using === 1 ? "that page" : "those pages"} to another preset, then delete this one.`,
        );
      presets = presets.filter((x) => x.id !== id);
      return null as T;
    }
    case "export_preset":
      return null as T;
    case "import_preset": {
      const copy: Preset = {
        ...PRECISE,
        id: nextPresetId++,
        builtin: false,
        name: freePresetName("Imported preset"),
      };
      presets = [...presets, copy];
      return clone(copy) as T;
    }
    case "get_page_preset":
      return clone(presetFor(args["conversationId"] as number)) as T;
    case "set_page_preset": {
      const id = args["conversationId"] as number;
      const next = presets.find((x) => x.id === (args["presetId"] as number));
      if (!next) return presetError("That item no longer exists.");
      const before = presetFor(id);
      pagePreset.set(id, next.id);
      const t = threads.get(id);
      if (t && before.id !== next.id) {
        const markerId = nextId++;
        const last = t.messages.at(-1);
        if (!last) return clone(next) as T;
        t.messages.push({
          message: {
            ...last.message,
            id: markerId,
            parentId: last.message.id,
            role: "system",
            content: "The model was switched here.",
            status: "complete",
          },
          siblings: { index: 0, count: 1, ids: [markerId] },
          attachments: [],
          sources: [],
          canvas: false,
          marker: { switch: "preset", to: next.name, where: "local" },
        });
        t.leafId = markerId;
      }
      return clone(next) as T;
    }
    case "get_page_model":
      return clone(pageModelView(args["conversationId"] as number)) as T;
    case "set_page_model": {
      const id = args["conversationId"] as number;
      const ref = args["model"] as ModelRef;
      if (ref.kind === "remote") {
        if (!remote || remote.id !== ref.engineId)
          return presetError(
            "That remote engine isn't connected. Choose a model on this computer instead.",
          );
        const was = pageModelRef.get(id);
        pageModelRef.set(id, ref);
        if (was?.kind !== "remote") addMarker(id, ref.model, "remote");
        return clone(pageModelView(id)) as T;
      }
      const target = libraryInstalled.find((x) => x.id === ref.modelId);
      if (!target) return presetError("That model is not installed.");
      const before = pageModelView(id);
      pageModelRef.set(id, ref);
      const t = threads.get(id);
      const last = t?.messages.at(-1);
      if (t && last && !(before.available && before.name === target.name)) {
        const markerId = nextId++;
        t.messages.push({
          message: {
            ...last.message,
            id: markerId,
            parentId: last.message.id,
            role: "system",
            content: "The model was switched here.",
            status: "complete",
          },
          siblings: { index: 0, count: 1, ids: [markerId] },
          attachments: [],
          sources: [],
          canvas: false,
          marker: { switch: "model", to: target.name, where: "local" },
        });
        t.leafId = markerId;
      }
      return clone(pageModelView(id)) as T;
    }
    case "list_connections":
      return clone(connections) as T;
    case "parse_connections": {
      const parsed = parseConnectionsMock(args["text"] as string);
      return (parsed instanceof Promise ? parsed : clone(parsed)) as T;
    }
    case "add_connections": {
      const specs = args["specs"] as ServerSpec[];
      for (const spec of specs) {
        if (connections.some((c) => c.name.toLowerCase() === spec.name.trim().toLowerCase()))
          return presetError("A connection with that name already exists. Pick another name.");
      }
      const added = specs.map((spec) => connectionViewFor(nextConnectionId++, spec));
      connections = [...connections, ...added];
      return clone(added) as T;
    }
    case "confirm_connection": {
      const c = findConnection(args["id"] as number);
      if (!c) return presetError("That item no longer exists.");
      c.confirmed = true;
      c.enabled = true;
      c.status = { kind: "ready" };
      if (c.tools.length === 0) {
        c.tools = [connectionTool("list_directory", "List the files in a folder.")];
        c.tokenEstimate = 210;
      }
      emitConnectionStatus(c);
      return clone(c) as T;
    }
    case "update_connection": {
      const c = findConnection(args["id"] as number);
      if (!c) return presetError("That item no longer exists.");
      const spec = args["spec"] as ServerSpec;
      c.name = spec.name;
      c.command = spec.command;
      c.args = [...spec.args];
      c.envKeys = Object.keys(spec.env);
      c.commandLine = commandLineFor(spec.command, spec.args);
      c.confirmed = false;
      c.status = { kind: "stopped" };
      c.tools = [];
      emitConnectionStatus(c);
      return clone(c) as T;
    }
    case "set_connection_enabled": {
      const c = findConnection(args["id"] as number);
      if (!c) return presetError("That item no longer exists.");
      c.enabled = args["on"] as boolean;
      if (c.enabled) {
        c.status = { kind: "ready" };
        if (c.tools.length === 0) {
          c.tools = [connectionTool("list_directory", "List the files in a folder.")];
          c.tokenEstimate = 210;
        }
      } else {
        c.status = { kind: "stopped" };
      }
      emitConnectionStatus(c);
      return clone(c) as T;
    }
    case "set_connection_tool": {
      const c = findConnection(args["id"] as number);
      if (!c) return presetError("That item no longer exists.");
      const tool = c.tools.find((t) => t.name === (args["tool"] as string));
      if (tool) tool.enabled = args["enabled"] as boolean;
      return clone(c) as T;
    }
    case "set_tool_always_allow": {
      const c = findConnection(args["id"] as number);
      if (!c) return presetError("That item no longer exists.");
      const tool = c.tools.find((t) => t.name === (args["tool"] as string));
      if (tool) tool.alwaysAllowed = args["on"] as boolean;
      return clone(c) as T;
    }
    case "restart_connection": {
      const c = findConnection(args["id"] as number);
      if (!c) return presetError("That item no longer exists.");
      c.status = { kind: "ready" };
      emitConnectionStatus(c);
      return clone(c) as T;
    }
    case "remove_connection": {
      connections = connections.filter((c) => c.id !== (args["id"] as number));
      return null as T;
    }
    case "answer_tool_ask": {
      const callId = args["callId"] as string;
      const resume = pendingToolAsks.get(callId);
      if (!resume) return false as T;
      pendingToolAsks.delete(callId);
      resume();
      return true as T;
    }
    case "remote_status":
      return clone(remote) as T;
    case "check_remote_code": {
      const r = checkRemoteCode(args["code"] as string);
      return (r instanceof Promise ? r : clone(r)) as T;
    }
    case "connect_remote": {
      await wait(700);
      const r = connectRemote(args["code"] as string, args["allowLanHttp"] as boolean);
      return (r instanceof Promise ? r : clone(r)) as T;
    }
    case "forget_remote":
      remote = null;
      return null as T;
    case "use_local_for_page": {
      const id = args["conversationId"] as number;
      const target = libraryInstalled.find((x) => x.isDefault && x.filePresent);
      if (!target)
        return presetError(
          "There is no model on this computer to switch to. Download one in Settings, under Models, then try again.",
        );
      const was = pageModelRef.get(id);
      pageModelRef.set(id, { kind: "local", modelId: target.id });
      if (was?.kind === "remote") addMarker(id, target.name, "local");
      return clone(pageModelView(id)) as T;
    }
    case "network_log":
      return netLog() as T;
    case "net_activity_now":
      return 0 as T;
    case "export_all":
      return { folder: "C:/Users/me/Documents/Nart export", count: pages.length } as T;
    case "export_conversation":
      return null as T;
    case "delete_all_data":
      return null as T;
    case "plugin:dialog|save":
      return "C:/Users/me/Documents/page.md" as T;
    case "list_conversations": {
      const q = typeof args["search"] === "string" ? args["search"].toLowerCase() : "";
      const list = q ? pages.filter((p) => p.title.toLowerCase().includes(q)) : pages;
      return clone([...list].sort((a, b) => b.updatedAt - a.updatedAt)) as T;
    }
    case "list_projects":
      return clone(projects.map(projectView)) as T;
    case "create_project": {
      const name = String(args["name"]).trim();
      if (name === "")
        // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- Tauri rejects with the AppError object
        return Promise.reject(appError("invalid", "Give the project a name."));
      const created: Project = {
        id: nextId++,
        name,
        instructions: "",
        folder: null,
        createdAt: Date.now(),
        pageCount: 0,
        indexedAt: null,
      };
      projects.push(created);
      return clone(projectView(created)) as T;
    }
    case "rename_project": {
      const project = projects.find((p) => p.id === args["id"]);
      if (!project)
        // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- Tauri rejects with the AppError object
        return Promise.reject(appError("invalid", "That project is no longer there."));
      project.name = String(args["name"]).trim();
      return clone(projectView(project)) as T;
    }
    case "set_project_instructions": {
      const project = projects.find((p) => p.id === args["id"]);
      if (!project)
        // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- Tauri rejects with the AppError object
        return Promise.reject(appError("invalid", "That project is no longer there."));
      project.instructions = String(args["instructions"]);
      return clone(projectView(project)) as T;
    }
    case "set_project_folder": {
      const project = projects.find((p) => p.id === args["id"]);
      if (!project)
        // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- Tauri rejects with the AppError object
        return Promise.reject(appError("invalid", "That project is no longer there."));
      const folder = args["folder"] as string | null;
      project.folder = folder;
      project.indexedAt = null;
      if (folder === null) indexStates.delete(project.id);
      else runIndex(project.id);
      return clone(projectView(project)) as T;
    }
    case "index_project":
      runIndex(args["id"] as ProjectId);
      return null as T;
    case "project_index_status":
      return clone(projectIndexStatus(args["id"] as ProjectId)) as T;
    case "open_project_file":
      return null as T;
    case "search_model_status":
      return clone({
        installed: searchModelInstalled,
        sizeBytes: searchModelSize,
        downloading: searchModelDownloading,
      } satisfies SearchModelStatus) as T;
    case "download_search_model":
      startSearchModelDownload();
      return null as T;
    case "speech_model_status":
      return clone({
        installed: false,
        sizeBytes: 59_707_625,
        downloading: false,
      } satisfies SpeechModelStatus) as T;
    case "download_speech_model":
      return null as T;
    case "cancel_speech_model_download":
      return null as T;
    case "list_microphones":
      return ["Microphone Array (Test)"] as T;
    case "start_dictation":
      return null as T;
    case "stop_dictation":
      return { text: "hello from the mock", limitReached: false } as T;
    case "cancel_dictation":
      return null as T;
    case "cancel_search_model_download":
      clearTimeout(searchModelTimer);
      searchModelDownloading = false;
      emitSearchModelDownload({
        downloaded: searchModelDownloaded,
        total: searchModelSize,
        bytesPerSec: null,
        state: "paused",
        message: null,
      });
      return undefined as T;
    case "delete_project": {
      const id = args["id"];
      projects = projects.filter((p) => p.id !== id);
      for (const p of pages) {
        if (p.projectId === id) p.projectId = null;
      }
      return null as T;
    }
    case "set_conversation_project": {
      const pageItem = pages.find((p) => p.id === args["conversationId"]);
      if (pageItem) pageItem.projectId = args["projectId"] as ProjectId | null;
      return null as T;
    }
    case "get_thread": {
      const id = args["conversationId"] as number;
      return clone(threads.get(id) ?? emptyThread(id)) as T;
    }
    case "get_canvas": {
      const c = canvases.get(args["conversationId"] as number);
      return (c ? clone(c) : null) as T;
    }
    case "open_canvas": {
      const id = args["conversationId"] as number;
      const rawTitle = String(args["title"]);
      const title = (rawTitle.trim() === "" ? "Canvas" : rawTitle.trim()).slice(0, 80);
      const lang = (args["lang"] as string | null) ?? null;
      const content = String(args["content"]);
      const old = canvases.get(id);
      if (old) {
        if (old.content !== content) canvasPrevious.set(id, old.content);
      } else {
        canvasPrevious.set(id, null);
      }
      const next: Canvas = {
        conversationId: id,
        title,
        lang,
        content,
        canUndo: (canvasPrevious.get(id) ?? null) !== null,
        open: true,
        updatedAt: Date.now(),
      };
      canvases.set(id, next);
      return clone(next) as T;
    }
    case "save_canvas": {
      const id = args["conversationId"] as number;
      const c = canvases.get(id);
      if (!c) return presetError("This page has no canvas yet.");
      const next: Canvas = {
        ...c,
        content: String(args["content"]),
        updatedAt: Date.now(),
      };
      canvases.set(id, next);
      return null as T;
    }
    case "set_canvas_open": {
      const id = args["conversationId"] as number;
      const c = canvases.get(id);
      if (c) canvases.set(id, { ...c, open: args["open"] === true });
      return null as T;
    }
    case "undo_canvas": {
      const id = args["conversationId"] as number;
      const c = canvases.get(id);
      const prev = canvasPrevious.get(id);
      if (!c || prev === null || prev === undefined)
        return presetError("There is nothing to undo.");
      canvasPrevious.set(id, c.content);
      const next: Canvas = {
        ...c,
        content: prev,
        canUndo: true,
        updatedAt: Date.now(),
      };
      canvases.set(id, next);
      return clone(next) as T;
    }
    case "attach_canvas": {
      const id = args["conversationId"] as number;
      const c = canvases.get(id);
      if (!c) return presetError("This page has no canvas yet.");
      return {
        id: nextId++,
        filename: `Canvas: ${c.title}`,
        tokens: Math.ceil(c.content.length / 4),
        byteSize: c.content.length,
        room: 4000,
        limit: 4000,
        picture: null,
      } as T;
    }
    case "save_canvas_file":
      return null as T;
    case "send_message": {
      let id = args["conversationId"] as number | null;
      if (id === null) {
        id = nextId++;
        pages = [page(id, "New page", Date.now(), args["projectId"] as ProjectId | null), ...pages];
        threads.set(id, emptyThread(id));
      }
      await wait(scene === "warn" ? 1800 : 200);
      return streamReply(
        id,
        args["text"] as string,
        (args["parentId"] as number | null) ?? null,
        args["think"] === true,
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
        limit: 3100,
        picture: null,
      } as T;
    }
    case "attach_picture": {
      const name = args["name"];
      const filename = typeof name === "string" && name !== "" ? name : "Pasted picture.png";
      return {
        id: nextId++,
        filename,
        tokens: 120,
        byteSize: 4096,
        room: 3100,
        limit: 3100,
        picture: { thumb: attachmentPicture(), width: 1, height: 1 },
      } as T;
    }
    case "picture_status":
      return {
        state: "ready",
        modelId: 1,
        modelName: "Qwen3.5 4B",
        addonBytes: null,
        message: null,
      } as T;
    case "attachment_picture":
      return attachmentPicture() as T;
    case "download_picture_addon":
      return null as T;
    case "cancel_picture_addon_download":
      return undefined as T;
    case "drop_attachment":
      return undefined as T;
    case "plugin:dialog|open":
      if (args["options"] && (args["options"] as { directory?: boolean }).directory)
        return "C:/Users/me/Documents" as T;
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
    case "stop_generation": {
      const replyId = args["assistantMessageId"] as number;
      stopped.add(replyId);
      const callId = `call-${String(replyId)}`;
      const pending = pendingToolAsks.get(callId);
      if (pending) {
        pendingToolAsks.delete(callId);
        pending();
      }
      return undefined as T;
    }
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
    case "start_compare":
      return startCompare(
        String(args["prompt"]),
        args["modelOne"] as number,
        args["modelTwo"] as number,
      ) as T;
    case "stop_compare":
      if (compareRunning !== null) compareStop = true;
      return undefined as T;
    case "retry_compare": {
      const c = compares.find((x) => x.id === args["id"]);
      if (!c) return presetError("That item no longer exists.");
      if (compareRunning !== null) return presetError("A comparison is already running.");
      if (c.reveal !== null) return presetError("This comparison already has a vote.");
      runCompare(c);
      return null as T;
    }
    case "get_compare": {
      const c = compares.find((x) => x.id === args["id"]);
      if (!c) return presetError("That item no longer exists.");
      return clone(compareView(c)) as T;
    }
    case "list_compares":
      return clone(
        [...compares].sort((x, y) => y.createdAt - x.createdAt).map(compareSummary),
      ) as T;
    case "vote_compare":
      return voteCompare(args["id"] as number, args["verdict"] as Verdict) as T;
    case "delete_compare":
      if (compareRunning !== null)
        return presetError("A comparison is running. Wait for it to finish, then try again.");
      compares = compares.filter((x) => x.id !== args["id"]);
      return null as T;
    case "keep_chatting":
      return keepChatting(args["id"] as number, args["side"] as "a" | "b") as T;
    case "beta_hardware_report":
      return `## Nart hardware report

- Nart version: 0.1.0
- Windows version: Windows 11 Home 26300
- CPU: AMD Ryzen 7 7730U (16 threads)
- RAM: 16.0 GB
- GPU 1: AMD Radeon(TM) Graphics, AMD, 0.5 GB dedicated, 8.0 GB shared, integrated
- Engine: b12329 (Vulkan)
- CPU-only remembered: no
- Speed check: 12.3 tokens per second
- Last used model: 2.4 GB, Q4_K_M
- Context: 8192 tokens

Nothing here was sent anywhere. You pasted it yourself.
` as T;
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
