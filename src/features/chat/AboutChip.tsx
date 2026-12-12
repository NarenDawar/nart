import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { commands } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

interface AboutChipProps {
  text: string;
  onDone: () => void;
}

/** Saves one suggested or chosen fact, above the message box. */
export function AboutChip({ text, onDone }: AboutChipProps) {
  const [value, setValue] = useState(text);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  useEffect(
    () => () => {
      clearTimeout(timer.current);
    },
    [],
  );

  const save = () => {
    const trimmed = value.trim();
    if (trimmed === "" || saving) return;
    setSaving(true);
    setProblem(null);
    commands.addAboutFact(trimmed).then(
      () => {
        setSaving(false);
        setSaved(true);
        timer.current = setTimeout(onDone, 3000);
      },
      (e: unknown) => {
        setSaving(false);
        setProblem(errorText(e));
      },
    );
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      e.preventDefault();
      save();
    } else if (e.key === "Escape") {
      e.preventDefault();
      onDone();
    }
  };

  return (
    <div className="about-chip" role="group" aria-label="Remember this about you">
      <span>Remember this about you?</span>
      <input
        className="about-chip__input"
        aria-label="Fact"
        maxLength={160}
        value={value}
        onChange={(e) => {
          setValue(e.target.value);
        }}
        onKeyDown={onKeyDown}
      />
      <button
        type="button"
        className="text-button text-button--primary"
        disabled={value.trim() === "" || saving}
        onClick={save}
      >
        Save
      </button>
      <button type="button" className="text-button" onClick={onDone}>
        Not now
      </button>
      {saved && <span role="status">Saved. You can change it in Settings.</span>}
      {problem !== null && <span role="alert">{problem}</span>}
    </div>
  );
}
