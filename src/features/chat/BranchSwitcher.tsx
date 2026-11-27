import type { MessageId, SiblingInfo } from "../../ipc/bindings";
import { Icon } from "../../icons";

interface BranchSwitcherProps {
  siblings: SiblingInfo;
  onSwitch: (id: MessageId) => void;
  disabled?: boolean;
}

/** "2 of 3" with previous / next, for edited messages and rewritten replies. */
export function BranchSwitcher({ siblings, onSwitch, disabled = false }: BranchSwitcherProps) {
  const { index, count, ids } = siblings;
  const prev = ids[index - 1];
  const next = ids[index + 1];
  return (
    <div className="branches" role="group" aria-label="Versions">
      <button
        type="button"
        className="icon-button icon-button--small"
        aria-label="Previous version"
        title="Previous version"
        disabled={disabled || prev === undefined}
        onClick={() => {
          if (prev !== undefined) onSwitch(prev);
        }}
      >
        <Icon.ChevronLeft size={14} />
      </button>
      <span className="branches__count">
        {index + 1} of {count}
      </span>
      <button
        type="button"
        className="icon-button icon-button--small"
        aria-label="Next version"
        title="Next version"
        disabled={disabled || next === undefined}
        onClick={() => {
          if (next !== undefined) onSwitch(next);
        }}
      >
        <Icon.ChevronRight size={14} />
      </button>
    </div>
  );
}
