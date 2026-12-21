import { memo, useContext, useEffect, useState, type ReactNode } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { Icon } from "../../icons";
import { CanvasContext } from "../canvas/CanvasContext";
import { codeTitle } from "../canvas/title";
import type { Token } from "./highlight";

/* Minimal shape of the syntax-tree nodes react-markdown hands to `pre`. */
interface HastNode {
  type: string;
  value?: string;
  tagName?: string;
  properties?: { className?: unknown };
  children?: HastNode[];
}

function textOf(node: HastNode | undefined): string {
  if (!node) return "";
  if (node.type === "text") return node.value ?? "";
  return (node.children ?? []).map(textOf).join("");
}

function languageOf(node: HastNode | undefined): string {
  const cls = node?.properties?.className;
  const list = Array.isArray(cls) ? cls : typeof cls === "string" ? [cls] : [];
  for (const c of list) {
    if (typeof c === "string" && c.startsWith("language-")) return c.slice("language-".length);
  }
  return "";
}

/** Copies `text` and says so for a moment. */
export function CopyButton({
  text,
  label = "Copy",
  className = "icon-button",
}: {
  text: string;
  label?: string;
  className?: string;
}) {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const t = setTimeout(() => {
      setCopied(false);
    }, 1600);
    return () => {
      clearTimeout(t);
    };
  }, [copied]);
  return (
    <button
      type="button"
      className={className}
      aria-label={copied ? "Copied" : label}
      title={copied ? "Copied" : label}
      data-done={copied}
      onClick={() => {
        void navigator.clipboard
          .writeText(text)
          .then(() => {
            setCopied(true);
          })
          .catch(() => undefined);
      }}
    >
      {copied ? <Icon.Check /> : <Icon.Copy />}
    </button>
  );
}

const HIGHLIGHT_DELAY_MS = 120;

function CodeBlock({ code, lang }: { code: string; lang: string }) {
  const ctx = useContext(CanvasContext);
  const [tokens, setTokens] = useState<{ code: string; lines: Token[][] } | null>(null);

  // Highlight after the text settles (a reply may still be streaming in).
  useEffect(() => {
    if (!lang) return;
    let cancelled = false;
    const t = setTimeout(() => {
      void import("./highlight")
        .then((m) => m.highlight(code, lang))
        .then((lines) => {
          if (!cancelled && lines) setTokens({ code, lines });
        })
        .catch(() => undefined);
    }, HIGHLIGHT_DELAY_MS);
    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  }, [code, lang]);

  // Until the highlight for this exact text is ready, show the text plainly.
  const lines = tokens?.code === code ? tokens.lines : null;
  let body: ReactNode = code;
  if (lines) {
    body = lines.map((line, i) => (
      <span key={i} className="code__line">
        {line.map((t, j) => (
          <span key={j} style={{ color: t.color, fontStyle: t.italic ? "italic" : undefined }}>
            {t.content}
          </span>
        ))}
        {i < lines.length - 1 ? "\n" : null}
      </span>
    ));
  }

  return (
    <figure className="code">
      <div className="code__bar">
        <span className="code__lang">{lang || "text"}</span>
        {ctx !== null && (
          <button
            type="button"
            className="text-button code__canvas"
            onClick={() => {
              ctx.openInCanvas(codeTitle(lang || null), lang || null, code);
            }}
          >
            Open in canvas
          </button>
        )}
        <CopyButton text={code} label="Copy code" className="icon-button icon-button--small" />
      </div>
      <pre className="code__pre" tabIndex={0}>
        <code>{body}</code>
      </pre>
    </figure>
  );
}

const components: Components = {
  pre({ node }) {
    const code = (node as HastNode | undefined)?.children?.find((c) => c.tagName === "code");
    return <CodeBlock code={textOf(code).replace(/\n$/, "")} lang={languageOf(code)} />;
  },
  // Links would navigate the app window away; show where they point instead.
  // Opening them in the browser comes with the network door work.
  a({ href, children }) {
    return (
      <span className="reply__link" title={href}>
        {children}
      </span>
    );
  },
  // Remote images are blocked by the CSP; keep the description.
  img({ alt }) {
    return alt ? <span className="reply__img">[{alt}]</span> : null;
  },
  table({ children }) {
    return (
      <div className="reply__table">
        <table>{children}</table>
      </div>
    );
  },
};

/** Markdown for replies: GitHub-style tables and lists, no raw HTML. */
export const Markdown = memo(function Markdown({ text }: { text: string }) {
  return (
    <ReactMarkdown remarkPlugins={[remarkGfm]} components={components} skipHtml>
      {text}
    </ReactMarkdown>
  );
});
