import { useEffect, useState, type SubmitEvent } from "react";
import { APP_NAME } from "../../brand";
import { commands } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import "../unlock/unlock.css";

/** What a lost passphrase means. Shown before one is set. */
export const NO_RECOVERY =
  "If you forget it, your pages can't be recovered. Not by you, and not by anyone else.";

type Form = "closed" | "set" | "remove";

/**
 * Lock the notebook with a passphrase instead of a key held by Windows, or
 * go back. Setting one warns first and asks for it twice.
 */
export function PassphraseControls() {
  const [on, setOn] = useState<boolean | null>(null);
  const [form, setForm] = useState<Form>("closed");
  const [first, setFirst] = useState("");
  const [second, setSecond] = useState("");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [done, setDone] = useState("");

  useEffect(() => {
    commands.keyMode().then(
      (m) => {
        setOn(m.passphrase);
      },
      () => {
        setOn(null);
      },
    );
  }, []);

  const close = () => {
    setForm("closed");
    setFirst("");
    setSecond("");
    setProblem(null);
  };

  const run = (work: Promise<unknown>, nowOn: boolean, message: string) => {
    setBusy(true);
    setProblem(null);
    work.then(
      () => {
        setOn(nowOn);
        setDone(message);
        close();
        setBusy(false);
      },
      (err: unknown) => {
        setProblem(errorText(err));
        setBusy(false);
      },
    );
  };

  const submit = (e: SubmitEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (busy) return;
    if (form === "set") {
      run(
        commands.setPassphrase(first, second),
        true,
        `Done. ${APP_NAME} will ask for this passphrase every time it opens.`,
      );
    } else if (form === "remove") {
      run(
        commands.removePassphrase(first),
        false,
        `The passphrase is removed. Windows holds the key again and ${APP_NAME} opens without asking.`,
      );
    }
  };

  if (on === null) return null;

  return (
    <div className="settings-sub passphrase">
      <h3 className="settings-sub__title">Lock with a passphrase</h3>
      <p className="settings-sub__lead">
        <strong>Windows key (the default).</strong> {APP_NAME} opens by itself. It protects your
        pages if the computer or its disk is copied or stolen, but not from someone who signs in to
        Windows as you.
      </p>
      <p className="settings-sub__lead">
        <strong>Passphrase.</strong> {APP_NAME} asks for it every time it opens, and the key is kept
        nowhere on this computer. It also protects your pages from someone who signs in to Windows
        as you while {APP_NAME} is closed. It does not help against a program that watches your
        keyboard or reads {APP_NAME}&rsquo;s memory while the notebook is open.
      </p>
      <p className="settings-sub__lead settings-sub__lead--strong">{NO_RECOVERY}</p>

      {on ? (
        <p className="settings-sub__lead" role="status">
          {done !== "" ? done : `A passphrase is set. ${APP_NAME} asks for it every time it opens.`}
        </p>
      ) : (
        done !== "" && (
          <p className="settings-sub__lead" role="status">
            {done}
          </p>
        )
      )}

      {form === "closed" ? (
        <button
          type="button"
          className="quiet-button"
          onClick={() => {
            setDone("");
            setForm(on ? "remove" : "set");
          }}
        >
          {on ? "Remove the passphrase" : "Set a passphrase"}
        </button>
      ) : (
        <form className="passphrase__form" onSubmit={submit}>
          <label className="unlock__label" htmlFor="pp-first">
            {form === "set" ? "New passphrase" : "Current passphrase"}
          </label>
          <input
            id="pp-first"
            className="fresh__input unlock__input"
            type="password"
            autoComplete={form === "set" ? "new-password" : "current-password"}
            spellCheck={false}
            autoFocus
            value={first}
            disabled={busy}
            onChange={(e) => {
              setFirst(e.target.value);
            }}
          />
          {form === "set" && (
            <>
              <label className="unlock__label passphrase__again" htmlFor="pp-second">
                Type it again
              </label>
              <input
                id="pp-second"
                className="fresh__input unlock__input"
                type="password"
                autoComplete="new-password"
                spellCheck={false}
                value={second}
                disabled={busy}
                onChange={(e) => {
                  setSecond(e.target.value);
                }}
              />
              <p className="settings-sub__lead passphrase__hint">
                Use at least 8 characters. A few ordinary words in a row work well.
              </p>
            </>
          )}
          {problem !== null && (
            <p className="fresh__problem" role="alert">
              {problem}
            </p>
          )}
          <div className="passphrase__actions">
            <button
              type="submit"
              className="primary-button"
              disabled={busy || first === "" || (form === "set" && second === "")}
            >
              {busy ? "Working…" : form === "set" ? "Lock with this passphrase" : "Remove it"}
            </button>
            <button type="button" className="text-button" disabled={busy} onClick={close}>
              Cancel
            </button>
          </div>
        </form>
      )}
    </div>
  );
}
