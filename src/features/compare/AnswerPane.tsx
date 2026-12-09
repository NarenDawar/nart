import { memo, useEffect, useState } from "react";
import type { Side } from "../../ipc/bindings";
import { Markdown } from "../chat/markdown";
import type { Answer } from "./useCompare";

/** The words for where a side is, shown under its heading. */
export function stateText(side: Side, answer: Answer, sharedReason: boolean): string {
  switch (answer.state) {
    case "waiting":
      return "Waiting";
    case "loading":
      return side === "a" ? "Loading the first model" : "Loading the second model";
    case "writing":
      return "Writing";
    case "done":
      return "Finished";
    case "failed":
      return sharedReason || answer.reason === null ? "Not finished" : answer.reason;
    case "idle":
      return "Not written yet";
  }
}

const AnswerText = memo(function AnswerText({ text }: { text: string }) {
  return <Markdown text={text} />;
});

/**
 * One answer, as A or B. The text itself is not a live region (it would
 * read every token); a hidden line announces only where the side is, and
 * only when that changes.
 */
export function AnswerPane({
  side,
  answer,
  name,
  sharedReason,
}: {
  side: Side;
  answer: Answer;
  /** Only after the vote. */
  name: string | null;
  /** The same reason stands for both sides and is shown once above them. */
  sharedReason: boolean;
}) {
  const label = side === "a" ? "Answer A" : "Answer B";
  const headingId = `answer-${side}-title`;
  const status = stateText(side, answer, sharedReason);
  const [announced, setAnnounced] = useState("");

  // Announce status changes, not tokens. A short wait folds quick changes
  // (loading, then writing a moment later) into one announcement.
  useEffect(() => {
    const t = setTimeout(() => {
      setAnnounced(`${label}: ${status}`);
    }, 600);
    return () => {
      clearTimeout(t);
    };
  }, [label, status]);

  return (
    <section
      className="answer"
      aria-labelledby={headingId}
      aria-busy={answer.state === "writing" || answer.state === "loading"}
      data-state={answer.state}
    >
      <header className="answer__head">
        <h2 id={headingId} className="answer__title">
          {label}
        </h2>
        <p className="answer__status" data-state={answer.state}>
          {(answer.state === "writing" || answer.state === "loading") && (
            <span className="answer__dot" aria-hidden="true" />
          )}
          {status}
        </p>
      </header>
      {name !== null && <p className="answer__name">{name}</p>}
      <div className="answer__body reply">
        {answer.text !== "" ? (
          <AnswerText text={answer.text} />
        ) : (
          <p className="answer__empty">
            {answer.state === "waiting" || answer.state === "loading" || answer.state === "writing"
              ? "The answer will appear here."
              : "No answer was written."}
          </p>
        )}
      </div>
      <p className="visually-hidden" aria-live="polite">
        {announced}
      </p>
    </section>
  );
}
