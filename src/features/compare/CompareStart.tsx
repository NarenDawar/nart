import type { KeyboardEvent } from "react";
import type { InstalledView } from "../../ipc/bindings";
import { Icon } from "../../icons";

export const MSG_NEEDS_TWO = "Compare needs two models on this computer";

function Picker({
  id,
  label,
  models,
  value,
  disabled,
  onChange,
}: {
  id: string;
  label: string;
  models: InstalledView[];
  value: number | null;
  disabled: boolean;
  onChange: (id: number) => void;
}) {
  return (
    <div className="compare-field">
      <label className="compare-field__label" htmlFor={id}>
        {label}
      </label>
      <span className="compare-select">
        <select
          id={id}
          className="compare-select__input"
          value={value === null ? "" : String(value)}
          disabled={disabled}
          onChange={(e) => {
            onChange(Number(e.target.value));
          }}
        >
          {models.map((m) => (
            <option key={m.id} value={String(m.id)}>
              {m.name}
            </option>
          ))}
        </select>
        <Icon.Chevron size={14} className="compare-select__chevron" />
      </span>
    </div>
  );
}

/**
 * Two model pickers (the second never offers the first choice), the
 * question and "Compare". The only place model names show before a vote.
 */
export function CompareStart({
  models,
  first,
  second,
  prompt,
  blocked,
  problem,
  onFirst,
  onSecond,
  onPrompt,
  onStart,
  onManage,
}: {
  /** Installed models whose files are present. */
  models: InstalledView[];
  first: number | null;
  second: number | null;
  prompt: string;
  /** Why Compare can't start now (another comparison runs), or null. */
  blocked: boolean;
  problem: string | null;
  onFirst: (id: number) => void;
  onSecond: (id: number) => void;
  onPrompt: (text: string) => void;
  onStart: () => void;
  onManage: () => void;
}) {
  if (models.length < 2) {
    return (
      <div className="compare-needs">
        <p className="compare-needs__title">{MSG_NEEDS_TWO}</p>
        <p className="compare-needs__body">
          {models.length === 1
            ? "You have one. Download another in Settings, under Models, then come back to put the two side by side."
            : "Download two in Settings, under Models, then come back to put them side by side."}
        </p>
        <button type="button" className="secondary-button" onClick={onManage}>
          Open Models in Settings
        </button>
      </div>
    );
  }

  const ready = !blocked && prompt.trim() !== "" && first !== null && second !== null;
  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && ready) {
      e.preventDefault();
      onStart();
    }
  };

  return (
    <form
      className="compare-start"
      onSubmit={(e) => {
        e.preventDefault();
        if (ready) onStart();
      }}
    >
      <div className="compare-start__pickers">
        <Picker
          id="compare-first"
          label="First model"
          models={models}
          value={first}
          disabled={blocked}
          onChange={onFirst}
        />
        <Picker
          id="compare-second"
          label="Second model"
          models={models.filter((m) => m.id !== first)}
          value={second}
          disabled={blocked}
          onChange={onSecond}
        />
      </div>
      <div className="compare-field">
        <label className="compare-field__label" htmlFor="compare-prompt">
          Your question
        </label>
        <textarea
          id="compare-prompt"
          className="compare-prompt"
          rows={4}
          value={prompt}
          placeholder="Ask both models the same thing"
          onChange={(e) => {
            onPrompt(e.target.value);
          }}
          onKeyDown={onKeyDown}
        />
      </div>
      <p className="compare-start__hint">
        Answers show as A and B, in an order picked at random. You learn which model wrote which
        after you vote. Both run on this computer, one after the other.
      </p>
      {problem !== null && (
        <p className="compare-problem" role="alert">
          {problem}
        </p>
      )}
      <div className="compare-start__actions">
        <button type="submit" className="primary-button" disabled={!ready}>
          Compare
        </button>
      </div>
    </form>
  );
}
