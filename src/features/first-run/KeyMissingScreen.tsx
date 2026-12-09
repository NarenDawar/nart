import { useState } from "react";
import { APP_NAME } from "../../brand";
import { commands } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

/** Shown for any failure other than a refused confirmation. */
const RESET_FAILED =
  "The locked notebook could not be deleted. Close every other window of the app, then try again.";
import { SetupFrame } from "./FirstRun";
import "../conversations/conversations.css";

const WORD = "RESET";

/**
 * "Start fresh": delete the notebook that can't be opened and begin again,
 * only after RESET is typed. Shared by every screen that can't unlock.
 */
export function StartFresh({ onReset, body }: { onReset: () => void; body: string }) {
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const ready = typed.trim() === WORD && !busy;

  const reset = () => {
    if (!ready) return;
    setBusy(true);
    setError(null);
    commands.resetAfterKeyLoss(WORD).then(onReset, (e: unknown) => {
      const invalid =
        typeof e === "object" && e !== null && (e as { kind?: unknown }).kind === "invalid";
      setError(invalid ? errorText(e) : RESET_FAILED);
      setBusy(false);
    });
  };

  return (
    <div className="fresh">
      <h2 className="fresh__title">Start fresh</h2>
      <p className="fresh__body">{body}</p>
      <label className="fresh__label" htmlFor="reset-word">
        Type {WORD} to delete the locked notebook
      </label>
      <div className="fresh__row">
        <input
          id="reset-word"
          className="fresh__input"
          type="text"
          autoComplete="off"
          spellCheck={false}
          value={typed}
          onChange={(e) => {
            setTyped(e.target.value);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") reset();
          }}
        />
        <button type="button" className="danger-button" disabled={!ready} onClick={reset}>
          Start fresh
        </button>
      </div>
      {error !== null && (
        <p className="fresh__problem" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/**
 * Shown when the database exists but can't be unlocked: Windows no longer
 * has its key (`missing`), or the key Windows has doesn't match it
 * (`wrong_key`, usually a folder copied from another computer). Nothing is
 * deleted unless the user types RESET and chooses Start fresh.
 */
export function KeyMissingScreen({
  reason = "missing",
  onReset,
}: {
  reason?: "missing" | "wrong_key";
  onReset: () => void;
}) {
  return (
    <SetupFrame>
      <section className="setup-step" aria-labelledby="key-title">
        <h1 id="key-title" className="setup-step__title" tabIndex={-1}>
          {APP_NAME} can&rsquo;t unlock your notebook
        </h1>
        {reason === "wrong_key" ? (
          <>
            <p className="setup-step__lead">
              Your pages are kept in a locked notebook on this computer. Windows holds a key for{" "}
              {APP_NAME}, but that key doesn&rsquo;t match this notebook.
            </p>
            <p className="setup-step__body">
              This usually means the {APP_NAME} folder was copied here from another computer, and
              its key stayed behind. It can also mean the notebook file was damaged. Without the
              right key, the old pages can&rsquo;t be read, by {APP_NAME} or by anyone else.
            </p>
            <p className="setup-step__body">
              If the folder came from another computer, your pages are still readable there: open{" "}
              {APP_NAME} on that computer. Trying again here won&rsquo;t help.
            </p>
          </>
        ) : (
          <>
            <p className="setup-step__lead">
              Your pages are kept in a locked notebook on this computer. Windows holds the key that
              unlocks it, and that key is gone.
            </p>
            <p className="setup-step__body">
              This can happen after Windows was reset or reinstalled, after a change of user
              account, or when the {APP_NAME} folder was copied from another computer. Without the
              key, the old pages can&rsquo;t be read, by {APP_NAME} or by anyone else.
            </p>
            <p className="setup-step__body">
              If you can put things back the way they were, for example by signing in to the Windows
              account you used before, do that and open {APP_NAME} again. Your pages will be there.
            </p>
          </>
        )}

        <StartFresh
          onReset={onReset}
          body={`${APP_NAME} deletes the locked notebook and makes a new, empty one. This can�t be undone. Models you downloaded stay, so you won�t need to download them again.`}
        />
      </section>
    </SetupFrame>
  );
}
