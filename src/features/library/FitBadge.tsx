import type { Fit } from "../../ipc/bindings";
import { wordsPerSecond } from "../first-run/format";

/**
 * How well a model would run on this PC, in the words the app sent
 * ("Runs well", "Runs, but slowly", "Too big for this PC", "Fit unknown").
 * The screen never rewrites them.
 */
export function FitBadge({ fit, label }: { fit: Fit | null; label: string }) {
  return (
    <span className="fit" data-fit={fit ?? "unknown"}>
      {label}
    </span>
  );
}

/** "about 23 words a second", or null when the speed is not known. */
export function speedText(tokensPerSec: number | null): string | null {
  if (tokensPerSec === null || tokensPerSec <= 0) return null;
  return `about ${String(wordsPerSecond(tokensPerSec))} words a second`;
}

/** The badge and, when known, the estimated speed beside it. */
export function FitLine({
  fit,
  label,
  tokensPerSec,
}: {
  fit: Fit | null;
  label: string;
  tokensPerSec: number | null;
}) {
  const speed = fit === "too_big" ? null : speedText(tokensPerSec);
  return (
    <span className="fit-line">
      <FitBadge fit={fit} label={label} />
      {speed !== null && <span className="fit-line__speed">{speed}</span>}
    </span>
  );
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** "Last used 2 hours ago", "Not used yet". */
export function lastUsedText(at: number | null, now = Date.now()): string {
  if (at === null) return "Not used yet";
  const ago = Math.max(0, now - at);
  const n = (v: number, one: string, many: string) => `${String(v)} ${v === 1 ? one : many}`;
  if (ago < MINUTE) return "Last used just now";
  if (ago < HOUR) return `Last used ${n(Math.round(ago / MINUTE), "minute", "minutes")} ago`;
  if (ago < DAY) return `Last used ${n(Math.round(ago / HOUR), "hour", "hours")} ago`;
  if (ago < 30 * DAY) return `Last used ${n(Math.round(ago / DAY), "day", "days")} ago`;
  return `Last used on ${new Date(at).toLocaleDateString(undefined, {
    day: "numeric",
    month: "long",
    year: "numeric",
  })}`;
}
