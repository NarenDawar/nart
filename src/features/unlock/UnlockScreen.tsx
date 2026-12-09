import { useEffect, useRef, useState, type SubmitEvent } from "react";
import { APP_NAME } from "../../brand";
import { commands } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { SetupFrame } from "../first-run/FirstRun";
import { StartFresh } from "../first-run/KeyMissingScreen";
import "./unlock.css";

/** Shown for any failure other than a wrong passphrase. */
const UNLOCK_FAILED = "Your notebook could not be opened just now. Try again in a moment.";

/**
 * The first screen when a passphrase is set. Nothing else has been opened or
 * started; a wrong passphrase is answered (after a short wait) in plain words.
 */
export function UnlockScreen({ onUnlocked }: { onUnlocked: () => void }) {
  const [passphrase, setPassphrase] = useState("");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [forgot, setForgot] = useState(false);
  const field = useRef<HTMLInputElement>(null);

  // A disabled field drops focus; give it back for the next try.
  useEffect(() => {
    if (!busy && problem !== null) field.current?.focus();
  }, [busy, problem]);

  const submit = (e: SubmitEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (busy || passphrase === "") return;
    setBusy(true);
    setProblem(null);
    commands.unlock(passphrase).then(onUnlocked, (err: unknown) => {
      const invalid =
        typeof err === "object" && err !== null && (err as { kind?: unknown }).kind === "invalid";
      setProblem(invalid ? errorText(err) : UNLOCK_FAILED);
      setPassphrase("");
      setBusy(false);
    });
  };

  return (
    <SetupFrame announce={busy ? "Opening your notebook" : ""}>
      <section className="setup-step" aria-labelledby="unlock-title">
        <h1 id="unlock-title" className="setup-step__title">
          Open your notebook
        </h1>
        <p className="setup-step__lead">
          Your notebook is locked with a passphrase. Type it to open your pages.
        </p>
        <form className="unlock" onSubmit={submit}>
          <label className="unlock__label" htmlFor="unlock-passphrase">
            Passphrase
          </label>
          <div className="unlock__row">
            <input
              id="unlock-passphrase"
              ref={field}
              className="fresh__input unlock__input"
              type="password"
              autoComplete="current-password"
              spellCheck={false}
              autoFocus
              value={passphrase}
              disabled={busy}
              aria-invalid={problem !== null}
              aria-describedby={problem !== null ? "unlock-problem" : undefined}
              onChange={(e) => {
                setPassphrase(e.target.value);
              }}
            />
            <button type="submit" className="primary-button" disabled={busy || passphrase === ""}>
              {busy ? "Opening…" : "Open notebook"}
            </button>
          </div>
          {problem !== null && (
            <p id="unlock-problem" className="fresh__problem" role="alert">
              {problem}
            </p>
          )}
        </form>

        {forgot ? (
          <StartFresh
            onReset={onUnlocked}
            body={`If you forgot it, your pages can't be recovered. Not by you, and not by anyone else. ${APP_NAME} can delete the locked notebook and make a new, empty one. This can't be undone. Models you downloaded stay.`}
          />
        ) : (
          <button
            type="button"
            className="text-button unlock__forgot"
            onClick={() => {
              setForgot(true);
            }}
          >
            I forgot my passphrase
          </button>
        )}
      </section>
    </SetupFrame>
  );
}
