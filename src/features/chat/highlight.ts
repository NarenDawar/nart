// Loaded lazily by the first code block. A handful of common languages, the
// JavaScript regex engine (no WebAssembly, which the CSP does not allow), and
// a theme whose colors are the `--code-*` tokens in design/tokens.css.
import { createCssVariablesTheme, createHighlighterCore, type HighlighterCore } from "shiki/core";
import { createJavaScriptRegexEngine } from "shiki/engine/javascript";

const theme = createCssVariablesTheme({
  name: "moss",
  variablePrefix: "--code-",
  variableDefaults: {},
  fontStyle: true,
});

const ALIASES: Record<string, string> = {
  js: "javascript",
  jsx: "javascript",
  mjs: "javascript",
  cjs: "javascript",
  javascript: "javascript",
  ts: "typescript",
  typescript: "typescript",
  tsx: "tsx",
  py: "python",
  python: "python",
  rs: "rust",
  rust: "rust",
  sh: "shellscript",
  bash: "shellscript",
  shell: "shellscript",
  zsh: "shellscript",
  shellscript: "shellscript",
  console: "shellscript",
  json: "json",
  html: "html",
  xml: "html",
  css: "css",
  sql: "sql",
};

let highlighter: Promise<HighlighterCore> | null = null;

function load(): Promise<HighlighterCore> {
  highlighter ??= createHighlighterCore({
    themes: [theme],
    langs: [
      import("shiki/langs/javascript.mjs"),
      import("shiki/langs/typescript.mjs"),
      import("shiki/langs/tsx.mjs"),
      import("shiki/langs/python.mjs"),
      import("shiki/langs/rust.mjs"),
      import("shiki/langs/shellscript.mjs"),
      import("shiki/langs/json.mjs"),
      import("shiki/langs/html.mjs"),
      import("shiki/langs/css.mjs"),
      import("shiki/langs/sql.mjs"),
    ],
    engine: createJavaScriptRegexEngine(),
  });
  return highlighter;
}

export interface Token {
  content: string;
  color: string | undefined;
  italic: boolean;
}

/** Lines of colored tokens, or `null` for a language not bundled. */
export async function highlight(code: string, lang: string): Promise<Token[][] | null> {
  const id = ALIASES[lang.toLowerCase()];
  if (!id) return null;
  const h = await load();
  const { tokens } = h.codeToTokens(code, { lang: id, theme: "moss" });
  return tokens.map((line) =>
    line.map((t) => ({
      content: t.content,
      color: t.color,
      // FontStyle.Italic is bit 1
      italic: ((t.fontStyle ?? 0) & 1) === 1,
    })),
  );
}
