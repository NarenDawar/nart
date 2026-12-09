import * as AlertDialog from "@radix-ui/react-alert-dialog";
import { useState } from "react";
import type { CompareId, CompareSummary, Reveal } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { Icon } from "../../icons";

export function verdictText(r: Reveal): string {
  switch (r.verdict) {
    case "a":
      return "A was better";
    case "b":
      return "B was better";
    case "tie":
      return "A tie";
    case "both_bad":
      return "Both were bad";
  }
}

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });

function DeleteComparison({
  item,
  onDelete,
}: {
  item: CompareSummary;
  onDelete: (id: CompareId) => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [working, setWorking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  const confirm = async () => {
    setWorking(true);
    setProblem(null);
    try {
      await onDelete(item.id);
      setOpen(false);
    } catch (e) {
      setProblem(errorText(e));
    } finally {
      setWorking(false);
    }
  };

  return (
    <AlertDialog.Root
      open={open}
      onOpenChange={(next) => {
        if (working) return;
        setOpen(next);
        if (!next) setProblem(null);
      }}
    >
      <AlertDialog.Trigger
        className="icon-button history__delete"
        aria-label={`Delete the comparison “${item.prompt}”`}
        title="Delete"
      >
        <Icon.Trash />
      </AlertDialog.Trigger>
      <AlertDialog.Portal>
        <AlertDialog.Overlay className="dialog__overlay" />
        <AlertDialog.Content className="dialog">
          <AlertDialog.Title className="dialog__title">Delete this comparison?</AlertDialog.Title>
          <AlertDialog.Description className="dialog__body">
            The question, both answers and the vote will be removed from this computer. Pages made
            with Keep chatting stay. This cannot be undone.
          </AlertDialog.Description>
          {problem !== null && (
            <p className="dialog__problem" role="alert">
              {problem}
            </p>
          )}
          <div className="dialog__actions">
            <AlertDialog.Cancel className="text-button" disabled={working}>
              Keep it
            </AlertDialog.Cancel>
            <button
              type="button"
              className="danger-button"
              disabled={working}
              onClick={() => void confirm()}
            >
              Delete comparison
            </button>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

/**
 * Earlier comparisons, newest first. A comparison names its models only
 * once it has been voted on.
 */
export function History({
  items,
  error,
  onOpen,
  onDelete,
}: {
  items: CompareSummary[] | null;
  error: string | null;
  onOpen: (id: CompareId) => void;
  onDelete: (id: CompareId) => Promise<void>;
}) {
  return (
    <section className="history" aria-labelledby="history-title">
      <h2 id="history-title" className="history__title">
        Earlier comparisons
      </h2>
      {error !== null && (
        <p className="compare-problem" role="alert">
          {error}
        </p>
      )}
      {items !== null && items.length === 0 && error === null && (
        <p className="history__empty">
          Comparisons you make are kept here, so you can come back to them.
        </p>
      )}
      {items !== null && items.length > 0 && (
        <ul className="history__list" aria-label="Earlier comparisons">
          {items.map((c) => (
            <li key={c.id} className="history__row">
              <button
                type="button"
                className="history__open"
                onClick={() => {
                  onOpen(c.id);
                }}
              >
                <span className="history__prompt">{c.prompt}</span>
                <span className="history__meta">
                  {c.reveal !== null ? (
                    <>
                      <span>
                        A: {c.reveal.nameA}, B: {c.reveal.nameB}
                      </span>
                      <span className="history__verdict">{verdictText(c.reveal)}</span>
                    </>
                  ) : (
                    <span>Not voted yet</span>
                  )}
                  <span>{when.format(c.createdAt)}</span>
                </span>
              </button>
              <DeleteComparison item={c} onDelete={onDelete} />
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
