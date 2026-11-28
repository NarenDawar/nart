import { useState } from "react";
import { APP_NAME } from "../../../brand";
import { commands } from "../../../ipc/bindings";
import { errorText } from "../../../ipc/errors";

export function Updates({ onNext }: { onNext: () => void }) {
  const [on, setOn] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = () => {
    setSaving(true);
    setError(null);
    commands.setUpdateChecks(on).then(onNext, (e: unknown) => {
      setError(errorText(e));
      setSaving(false);
    });
  };

  return (
    <section className="setup-step" aria-labelledby="updates-title">
      <h1 id="updates-title" className="setup-step__title" tabIndex={-1}>
        Check for updates automatically?
      </h1>
      <p className="setup-step__lead">
        {APP_NAME} can ask the internet now and then whether a newer version is out. Each check
        shows in the network log. Left off, {APP_NAME} stays offline, and you can check by hand in
        Settings whenever you like.
      </p>
      <label className="switch-row">
        <input
          type="checkbox"
          role="switch"
          className="switch"
          checked={on}
          onChange={(e) => {
            setOn(e.target.checked);
          }}
        />
        <span>Check for updates automatically</span>
      </label>
      {error !== null && (
        <div className="setup-problem" role="alert">
          <p>{error}</p>
        </div>
      )}
      <div className="setup-step__actions">
        <button type="button" className="primary-button" onClick={save} disabled={saving}>
          Continue
        </button>
      </div>
    </section>
  );
}
