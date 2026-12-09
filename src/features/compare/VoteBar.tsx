import { useEffect } from "react";
import type { Verdict } from "../../ipc/bindings";

export const VOTES: { verdict: Verdict; label: string; key: string }[] = [
  { verdict: "a", label: "A is better", key: "a" },
  { verdict: "b", label: "B is better", key: "b" },
  { verdict: "tie", label: "Tie", key: "t" },
  { verdict: "both_bad", label: "Both are bad", key: "x" },
];

export const MSG_VOTE_WAITS = "Both answers have to finish before you can vote";

/** True when a key press belongs to whatever has focus, not to the vote. */
function typingSomewhere(e: KeyboardEvent): boolean {
  if (e.ctrlKey || e.altKey || e.metaKey || e.shiftKey || e.repeat || e.isComposing) return true;
  const t = e.target;
  if (!(t instanceof HTMLElement)) return false;
  if (t.isContentEditable) return true;
  if (t.closest("[role='dialog'], [role='alertdialog'], [role='menu']")) return true;
  return (
    t instanceof HTMLInputElement ||
    t instanceof HTMLTextAreaElement ||
    t instanceof HTMLSelectElement
  );
}

/**
 * The four verdicts, with keys a, b, t and x. Closed until both answers
 * are finished; after the vote the chosen one stays marked.
 */
export function VoteBar({
  canVote,
  chosen,
  busy,
  onVote,
}: {
  canVote: boolean;
  /** The verdict given, once voted. */
  chosen: Verdict | null;
  /** The vote is being saved. */
  busy: boolean;
  onVote: (verdict: Verdict) => void;
}) {
  const open = canVote && chosen === null && !busy;

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || typingSomewhere(e)) return;
      const hit = VOTES.find((v) => v.key === e.key.toLowerCase());
      if (!hit) return;
      e.preventDefault();
      onVote(hit.verdict);
    };
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("keydown", onKey);
    };
  }, [open, onVote]);

  return (
    <div className="vote">
      <h2 className="vote__title" id="vote-title">
        Which answer is better?
      </h2>
      <div
        className="vote__buttons"
        role="group"
        aria-labelledby="vote-title"
        aria-describedby={chosen === null && !canVote ? "vote-waits" : undefined}
      >
        {VOTES.map((v) => (
          <button
            key={v.verdict}
            type="button"
            className="vote__button"
            aria-keyshortcuts={v.key}
            aria-pressed={chosen === null ? undefined : chosen === v.verdict}
            aria-disabled={chosen === v.verdict ? true : undefined}
            disabled={!open && chosen !== v.verdict}
            data-chosen={chosen === v.verdict ? "true" : undefined}
            onClick={() => {
              if (open) onVote(v.verdict);
            }}
          >
            <span>{v.label}</span>
            <kbd className="vote__key" aria-hidden="true">
              {v.key.toUpperCase()}
            </kbd>
          </button>
        ))}
      </div>
      {chosen === null && !canVote && (
        <p className="vote__note" id="vote-waits">
          {MSG_VOTE_WAITS}
        </p>
      )}
    </div>
  );
}
