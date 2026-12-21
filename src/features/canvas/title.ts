/** The canvas title for a code block: "<lang> code", or "Code" for plain text. */
export function codeTitle(lang: string | null): string {
  const l = lang?.trim() ?? "";
  return l === "" ? "Code" : `${l} code`;
}

/** The canvas title for a reply: its first line, without markdown marks, up to 60 characters. */
export function replyTitle(markdown: string): string {
  const line = markdown.split(/\r?\n/).find((l) => l.trim() !== "");
  if (line === undefined) return "Reply";
  const text = line
    .trim()
    .replace(/^(?:[-*+]|\d+\.)\s+/, "")
    .replace(/[#*_>`]/g, "")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, 60)
    .trimEnd();
  return text === "" ? "Reply" : text;
}
