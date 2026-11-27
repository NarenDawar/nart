import { useId, useState } from "react";
import { Icon } from "../../icons";

/**
 * The quiet line where older messages were condensed. The originals stay on
 * the page; clicking shows the note the model reads in their place.
 */
export function CondensedMark({ summary }: { summary: string }) {
  const [open, setOpen] = useState(false);
  const noteId = useId();
  return (
    <div className="condensed" data-open={open}>
      <button
        type="button"
        className="condensed__toggle"
        aria-expanded={open}
        aria-controls={noteId}
        onClick={() => {
          setOpen((o) => !o);
        }}
      >
        <span>Earlier messages condensed to make room</span>
        <Icon.Chevron size={14} className="condensed__chevron" />
      </button>
      {open && (
        <div id={noteId} className="condensed__note">
          <p className="condensed__lead">
            What the model now reads in place of the messages above:
          </p>
          <p className="condensed__summary">{summary}</p>
        </div>
      )}
    </div>
  );
}
