export type InkState = "ok" | "warn";

interface InkMarginProps {
  /** Share of the model's memory in use, 0 to 1. */
  fraction: number;
  state: InkState;
  /** Where earlier messages were condensed, as positions 0 (top) to 1 (bottom). */
  marks: number[];
}

const clamp = (n: number) => Math.min(1, Math.max(0, Number.isFinite(n) ? n : 0));

/**
 * The signature detail: a thin line down the left of the page that fills like
 * ink as memory fills, turns to the warning tint near the limit, and carries
 * a small tick where older messages were condensed. Decorative for screen
 * readers; the composer says the same thing in words.
 */
export function InkMargin({ fraction, state, marks }: InkMarginProps) {
  const pct = Math.round(clamp(fraction) * 100);
  return (
    <div className="ink-margin" data-state={state} aria-hidden="true">
      <div className="ink-margin__fill" style={{ height: `${String(pct)}%` }} />
      {marks.map((m, i) => (
        <div
          key={i}
          className="ink-margin__mark"
          style={{ top: `${String(Math.round(clamp(m) * 100))}%` }}
        />
      ))}
    </div>
  );
}
