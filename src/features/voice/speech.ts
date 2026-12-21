/** Plain words to read aloud from a reply's Markdown. */
export function speechText(markdown: string): string {
  let text = markdown.replace(/(```|~~~)[\s\S]*?\1/g, "(code)");
  text = text.replace(/!\[[^\]]*\]\([^)]*\)/g, "");
  text = text.replace(/\[([^\]]*)\]\([^)]*\)/g, "$1");
  text = text.replace(/`([^`]*)`/g, "$1");
  text = text.replace(
    /^[ \t]*\|?[ \t]*:?-{1,}:?[ \t]*(?:\|[ \t]*:?-{1,}:?[ \t]*)*\|?[ \t]*$/gm,
    "",
  );
  text = text.replace(/^[ \t]*#{1,6}[ \t]*/gm, "");
  text = text.replace(/^[ \t]*(?:>[ \t]?)+/gm, "");
  text = text.replace(/^[ \t]*(?:[-*+]|\d+[.)])[ \t]+/gm, "");
  text = text.replace(/[#*_>~|]/g, "");
  return text.replace(/\s+/g, " ").trim();
}

/** Split text into pieces of at most `max` characters, keeping sentences whole when they fit. */
export function chunks(text: string, max = 200): string[] {
  const clean = text.trim();
  if (clean === "") return [];
  const sentences = clean
    .split(/(?<=[.!?])(?=\s)/)
    .map((s) => s.trim())
    .filter((s) => s !== "");
  const out: string[] = [];
  let current = "";
  for (const sentence of sentences) {
    if (sentence.length > max) {
      if (current !== "") {
        out.push(current);
        current = "";
      }
      let rest = sentence;
      while (rest.length > max) {
        const space = rest.lastIndexOf(" ", max);
        const cut = space > 0 ? space : max;
        out.push(rest.slice(0, cut).trimEnd());
        rest = rest.slice(cut).trimStart();
      }
      if (rest !== "") current = rest;
      continue;
    }
    if (current === "") current = sentence;
    else if (current.length + 1 + sentence.length <= max) current = `${current} ${sentence}`;
    else {
      out.push(current);
      current = sentence;
    }
  }
  if (current !== "") out.push(current);
  return out;
}

/** Put dictated text into the field, replacing any selection, with a space before it when needed. */
export function insertAtCaret(
  value: string,
  start: number,
  end: number,
  text: string,
): { value: string; caret: number } {
  const from = Math.max(0, Math.min(start, value.length));
  const to = Math.max(from, Math.min(end, value.length));
  const before = value.slice(0, from);
  const needsSpace = before !== "" && !/\s/.test(before.slice(-1));
  const inserted = needsSpace ? ` ${text}` : text;
  return {
    value: before + inserted + value.slice(to),
    caret: before.length + inserted.length,
  };
}

/** The installed voice to read with: exact name, else first local English voice, else first local. */
export function pickVoice(
  voices: SpeechSynthesisVoice[],
  name: string,
): SpeechSynthesisVoice | null {
  const local = voices.filter((v) => v.localService);
  const exact = local.find((v) => v.name === name);
  if (exact !== undefined) return exact;
  const english = local.find((v) => v.lang.toLowerCase().startsWith("en"));
  if (english !== undefined) return english;
  return local[0] ?? null;
}
