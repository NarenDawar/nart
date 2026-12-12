import { useCallback, useEffect, useRef, useState } from "react";
import { APP_NAME } from "../../brand";
import { commands, type SummonStatus } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { Switch } from "./Switch";

const DEFAULT_SHORTCUT = "Alt+Shift+Space";

/** The key name for a keyboard event's `code`. */
function keyName(code: string): string {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (/^F([1-9]|1[0-2])$/.test(code)) return code;
  if (code === "Space") return "Space";
  return code;
}

/** The system-wide shortcut that brings the window forward, and its switch. */
export function SummonShortcut() {
  const [status, setStatus] = useState<SummonStatus | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [recording, setRecording] = useState(false);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    commands.summonStatus().then(
      (s) => {
        if (mounted.current) setStatus(s);
      },
      (e: unknown) => {
        if (mounted.current) setLoadError(errorText(e));
      },
    );
    return () => {
      mounted.current = false;
    };
  }, []);

  const save = useCallback((shortcut: string) => {
    commands.setSummonShortcut(shortcut).then(
      (next) => {
        if (!mounted.current) return;
        setStatus(next);
        setProblem(null);
      },
      (e: unknown) => {
        if (!mounted.current) return;
        setProblem(errorText(e));
      },
    );
  }, []);

  useEffect(() => {
    if (!recording) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") {
        setRecording(false);
        return;
      }
      if (e.key === "Control" || e.key === "Alt" || e.key === "Shift" || e.key === "Meta") return;
      const parts: string[] = [];
      if (e.ctrlKey) parts.push("Ctrl");
      if (e.altKey) parts.push("Alt");
      if (e.shiftKey) parts.push("Shift");
      parts.push(keyName(e.code));
      setRecording(false);
      save(parts.join("+"));
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [recording, save]);

  if (status === null) {
    return loadError === null ? null : (
      <p className="settings-problem" role="alert">
        {loadError}
      </p>
    );
  }

  const on = status.shortcut !== "";

  return (
    <>
      <Switch
        label={`Open ${APP_NAME} from anywhere`}
        help={`Press the shortcut in any app to bring ${APP_NAME} to the front, and again to tuck it away. Works while ${APP_NAME} is open.`}
        checked={on}
        onChange={(next) => {
          save(next ? DEFAULT_SHORTCUT : "");
        }}
      />
      {on && (
        <div className="setting shortcut">
          <span className="setting__label">Shortcut</span>
          {recording ? (
            <span className="shortcut__listening" role="status">
              Press the new shortcut. Esc cancels.
            </span>
          ) : (
            <span className="shortcut__keys">
              {status.shortcut.split("+").map((part) => (
                <kbd key={part} className="shortcut__key">
                  {part}
                </kbd>
              ))}
            </span>
          )}
          <button
            type="button"
            className="secondary-button"
            onClick={() => {
              setRecording((r) => !r);
            }}
          >
            {recording ? "Cancel" : "Change"}
          </button>
        </div>
      )}
      {problem !== null && (
        <p className="settings-problem" role="alert">
          {problem}
        </p>
      )}
      {on && !status.active && problem === null && (
        <p className="setting__help" role="status">
          Another app is using this shortcut, so it isn't working right now. Choose a different one.
        </p>
      )}
    </>
  );
}
