// Everything the end-to-end run sets up outside the app: an isolated data
// folder, a local web server that serves the test model, and the catalog that
// points first run at that server. Nothing here reaches the internet, and
// nothing touches the real data folder or the Windows Credential Manager.
import { createHash, randomBytes } from "node:crypto";
import {
  appendFileSync,
  createReadStream,
  existsSync,
  mkdirSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer, type Server } from "node:http";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { pipeline } from "node:stream/promises";

export const MODEL_FILE = "SmolLM2-135M-Instruct-Q8_0.gguf";
export const SECOND_MODEL_ID = "e2e-second";
export const SECOND_MODEL_NAME = "Second test model";

/** Where the test model lives: MOSS_E2E_MODEL, the dev folder, or the CI cache. */
export function findModel(): string {
  const candidates = [
    process.env["MOSS_E2E_MODEL"],
    process.env["MOSS_TEST_MODEL"],
    join(process.env["LOCALAPPDATA"] ?? "", "localchat-dev", MODEL_FILE),
    join(homedir(), "localchat-test-models", MODEL_FILE),
  ].filter((p): p is string => typeof p === "string" && p !== "");
  const found = candidates.find((p) => existsSync(p));
  if (found === undefined) {
    throw new Error(
      `The test model ${MODEL_FILE} was not found. Set MOSS_E2E_MODEL to its path. Looked in: ${candidates.join(", ")}`,
    );
  }
  return found;
}

async function sha256Of(path: string): Promise<string> {
  const hash = createHash("sha256");
  await pipeline(createReadStream(path), hash);
  return hash.digest("hex");
}

export interface Harness {
  /** Folder for this run's data, the catalog and the request log. */
  root: string;
  dataDir: string;
  requestLog: string;
  server: Server;
  /** Environment for the app (and for tauri-driver, which passes it on). */
  env: Record<string, string>;
}

/** Serves one file with Range support and records every request. */
function serveModel(path: string, requestLog: string): Promise<{ server: Server; port: number }> {
  const size = statSync(path).size;
  const server = createServer((req, res) => {
    appendFileSync(
      requestLog,
      `${req.method ?? ""} ${req.url ?? ""} range=${req.headers.range ?? "-"}\n`,
    );
    if (req.url !== `/${MODEL_FILE}`) {
      res.writeHead(404).end();
      return;
    }
    let start = 0;
    let end = size - 1;
    const m = /^bytes=(\d*)-(\d*)$/.exec(req.headers.range ?? "");
    if (m) {
      if (m[1] !== "") start = Number(m[1]);
      if (m[2] !== "") end = Math.min(end, Number(m[2]));
      if (start > end || start >= size) {
        res.writeHead(416, { "Content-Range": `bytes */${String(size)}` }).end();
        return;
      }
    }
    const partial = m !== null;
    res.writeHead(partial ? 206 : 200, {
      "Content-Type": "application/octet-stream",
      "Accept-Ranges": "bytes",
      "Content-Length": end - start + 1,
      ...(partial
        ? { "Content-Range": `bytes ${String(start)}-${String(end)}/${String(size)}` }
        : {}),
    });
    if (req.method === "HEAD") {
      res.end();
      return;
    }
    createReadStream(path, { start, end }).pipe(res);
  });
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      if (addr === null || typeof addr === "string") reject(new Error("no server address"));
      else resolve({ server, port: addr.port });
    });
  });
}

export async function startHarness(): Promise<Harness> {
  const model = findModel();
  const root = join(tmpdir(), `moss-e2e-${randomBytes(4).toString("hex")}`);
  const dataDir = join(root, "data");
  mkdirSync(dataDir, { recursive: true });
  const requestLog = join(root, "requests.log");
  writeFileSync(requestLog, "");

  const { server, port } = await serveModel(model, requestLog);
  const sha256 = await sha256Of(model);
  const entry = {
    name: "SmolLM2 test model",
    blurb: "A tiny model for the automated tests.",
    repo: "local/test",
    file: MODEL_FILE,
    url: `http://127.0.0.1:${String(port)}/${MODEL_FILE}`,
    sha256,
    size_bytes: statSync(model).size,
    license: "Apache-2.0",
    params_b: 0.135,
    max_context: 8192,
  };
  const catalog = join(root, "catalog.json");
  writeFileSync(
    catalog,
    JSON.stringify({
      models: [
        { role: "default", id: "e2e-default", ...entry },
        { role: "fallback", id: "e2e-fallback", ...entry },
        {
          ...entry,
          role: "library",
          id: "e2e-second",
          name: "Second test model",
          file: "Second-test-model-Q8_0.gguf",
        },
      ],
    }),
  );

  return {
    root,
    dataDir,
    requestLog,
    server,
    env: {
      MOSS_DEV_DATA_DIR: dataDir,
      MOSS_DEV_KEY: "file",
      MOSS_CATALOG_OVERRIDE: catalog,
      MOSS_E2E_REQUEST_LOG: requestLog,
    },
  };
}
