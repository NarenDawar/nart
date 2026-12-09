import { getVersion } from "@tauri-apps/api/app";
import { useEffect, useRef, useState } from "react";
import { APP_NAME } from "../../brand";
import { commands } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

/** The last Settings section: the app version and a one-click hardware report. */
export function About() {
  const [version, setVersion] = useState("");
  const [text, setText] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  useEffect(() => {
    getVersion().then(
      (v) => {
        setVersion(v);
      },
      () => undefined,
    );
    return () => {
      clearTimeout(timer.current);
    };
  }, []);

  const copy = async () => {
    setProblem(null);
    setCopied(false);
    setText(null);
    let report: string;
    try {
      report = await commands.betaHardwareReport();
    } catch (e) {
      setProblem(errorText(e));
      return;
    }
    try {
      await navigator.clipboard.writeText(report);
    } catch {
      setText(report);
      setProblem("Could not copy. Select the text below and copy it.");
      return;
    }
    setCopied(true);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => {
      setCopied(false);
    }, 2000);
  };

  return (
    <section className="settings-section" aria-labelledby="set-about">
      <h2 className="settings-section__title" id="set-about" tabIndex={-1}>
        About
      </h2>
      <p className="settings-section__lead">
        {APP_NAME} {version}
      </p>
      <p className="settings-sub__lead">
        If you are testing {APP_NAME}, paste this into a hardware report on GitHub.
      </p>
      <div className="settings-actions">
        <button
          type="button"
          className="secondary-button"
          onClick={() => {
            void copy();
          }}
        >
          Copy hardware report
        </button>
      </div>
      {copied && (
        <p className="settings-note" role="status">
          Copied
        </p>
      )}
      {problem !== null && (
        <p className="settings-note" role="alert">
          {problem}
        </p>
      )}
      {text !== null && (
        <textarea
          readOnly
          aria-label="Hardware report"
          value={text}
          rows={12}
          className="about__report"
        />
      )}
    </section>
  );
}
