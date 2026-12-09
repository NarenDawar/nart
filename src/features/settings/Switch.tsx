import { useId } from "react";

/** A labelled on/off switch with a line of help under it. */
export function Switch({
  label,
  help,
  checked,
  onChange,
}: {
  label: string;
  help: string;
  checked: boolean;
  onChange: (on: boolean) => void;
}) {
  const helpId = useId();
  return (
    <div className="setting setting--switch">
      <label className="switch-row">
        <input
          type="checkbox"
          role="switch"
          className="switch"
          checked={checked}
          aria-describedby={helpId}
          onChange={(e) => {
            onChange(e.target.checked);
          }}
        />
        <span className="setting__label">{label}</span>
      </label>
      <p className="setting__help" id={helpId}>
        {help}
      </p>
    </div>
  );
}
