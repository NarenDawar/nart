import * as AlertDialog from "@radix-ui/react-alert-dialog";
import { useCallback, useEffect, useId, useRef, useState, type SyntheticEvent } from "react";
import { APP_NAME } from "../../brand";
import { commands, type RemoteView } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import "./remote.css";

/** Shown when the saved engine uses plain http on the local network. */
export const LAN_WARNING =
  "This engine uses plain http on your local network, so anyone on that network could read your messages and the key. Use it only on a network you trust.";

function reachability(r: RemoteView): string {
  if (r.reachable === true) return "Answered the last time it was asked";
  if (r.reachable === false) return "Not reachable the last time it was asked";
  return `Not asked since ${APP_NAME} opened`;
}

function CodeForm({
  replacing,
  onConnected,
  onCancel,
}: {
  /** A saved engine exists: ask before replacing it. */
  replacing: RemoteView | null;
  onConnected: (v: RemoteView) => void;
  onCancel?: () => void;
}) {
  const inputId = useId();
  const helpId = useId();
  const problemId = useId();
  const [code, setCode] = useState("");
  const [working, setWorking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  /** Asking before connecting: replacing the saved engine, plain http, or both. */
  const [confirm, setConfirm] = useState<{ lanHttp: boolean } | null>(null);
  const input = useRef<HTMLInputElement>(null);

  const fail = (e: unknown) => {
    setWorking(false);
    setProblem(errorText(e));
    input.current?.focus();
  };

  const connect = (allowLanHttp: boolean) => {
    setConfirm(null);
    setWorking(true);
    setProblem(null);
    commands.connectRemote(code.trim(), allowLanHttp).then((v) => {
      setWorking(false);
      setCode("");
      onConnected(v);
    }, fail);
  };

  const submit = (e: SyntheticEvent) => {
    e.preventDefault();
    if (working) return;
    if (code.trim() === "") {
      setProblem("Paste the connection code the notebook printed first.");
      input.current?.focus();
      return;
    }
    setProblem(null);
    // Read the code first, sending nothing, so a plain-http engine on the
    // local network is asked about before the key goes anywhere.
    commands.checkRemoteCode(code.trim()).then((c) => {
      if (c.lanHttp || replacing) setConfirm({ lanHttp: c.lanHttp });
      else connect(false);
    }, fail);
  };

  return (
    <form className="remote-form" onSubmit={submit} noValidate>
      <label className="setting__label" htmlFor={inputId}>
        Connection code
      </label>
      <p className="setting__help" id={helpId}>
        One line starting with nart1. It holds a key, so treat it like a password: don&rsquo;t share
        it or save it in the notebook.
      </p>
      <div className="remote-form__row">
        <input
          ref={input}
          id={inputId}
          className="fresh__input remote-form__input"
          type="password"
          autoComplete="off"
          spellCheck={false}
          placeholder="nart1:…"
          aria-describedby={problem === null ? helpId : `${helpId} ${problemId}`}
          aria-invalid={problem !== null}
          value={code}
          disabled={working}
          onChange={(e) => {
            setCode(e.target.value);
            setProblem(null);
          }}
        />
        <button type="submit" className="primary-button" disabled={working}>
          {working ? "Connecting…" : "Connect"}
        </button>
        {onCancel && (
          <button type="button" className="quiet-button" disabled={working} onClick={onCancel}>
            Cancel
          </button>
        )}
      </div>
      {working && (
        <p className="settings-note" role="status">
          Checking the engine. This can take a few seconds.
        </p>
      )}
      {problem !== null && (
        <p className="settings-problem" id={problemId} role="alert">
          {problem} Nothing was saved.
        </p>
      )}
      <AlertDialog.Root
        open={confirm !== null}
        onOpenChange={(open) => {
          if (!open) setConfirm(null);
        }}
      >
        <AlertDialog.Portal>
          <AlertDialog.Overlay className="dialog__overlay" />
          <AlertDialog.Content
            className="dialog"
            onCloseAutoFocus={(e) => {
              // Back to the code, not the Connect button.
              if (input.current) {
                e.preventDefault();
                input.current.focus();
              }
            }}
          >
            <AlertDialog.Title className="dialog__title">
              {confirm?.lanHttp ? "Connect over plain http?" : "Replace your remote engine?"}
            </AlertDialog.Title>
            <AlertDialog.Description asChild>
              <div className="dialog__body">
                {confirm?.lanHttp && <p>{LAN_WARNING}</p>}
                {replacing && (
                  <p>
                    The saved engine ({replacing.label}) and its key will be forgotten. Pages that
                    use it move to the new one if it offers the same model; otherwise they ask you
                    to choose.
                  </p>
                )}
              </div>
            </AlertDialog.Description>
            <div className="dialog__actions">
              <AlertDialog.Cancel className="text-button">
                {replacing ? "Keep the saved one" : "Cancel"}
              </AlertDialog.Cancel>
              <AlertDialog.Action
                className="primary-button"
                onClick={() => {
                  connect(confirm?.lanHttp ?? false);
                }}
              >
                {confirm?.lanHttp ? "Connect anyway" : "Replace it"}
              </AlertDialog.Action>
            </div>
          </AlertDialog.Content>
        </AlertDialog.Portal>
      </AlertDialog.Root>
    </form>
  );
}

function Forget({ onForgotten }: { onForgotten: () => void }) {
  const [open, setOpen] = useState(false);
  const [working, setWorking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  const forget = () => {
    setWorking(true);
    setProblem(null);
    commands.forgetRemote().then(
      () => {
        setWorking(false);
        setOpen(false);
        onForgotten();
      },
      (e: unknown) => {
        setWorking(false);
        setProblem(errorText(e));
      },
    );
  };

  return (
    <AlertDialog.Root
      open={open}
      onOpenChange={(next) => {
        if (working) return;
        setOpen(next);
        if (!next) setProblem(null);
      }}
    >
      <AlertDialog.Trigger className="secondary-button">Forget this engine</AlertDialog.Trigger>
      <AlertDialog.Portal>
        <AlertDialog.Overlay className="dialog__overlay" />
        <AlertDialog.Content className="dialog">
          <AlertDialog.Title className="dialog__title">
            Forget your remote engine?
          </AlertDialog.Title>
          <AlertDialog.Description className="dialog__body">
            Its address and key are removed from this computer. Pages that used it keep everything
            they hold and can switch to a model on this computer.
          </AlertDialog.Description>
          {problem !== null && (
            <p className="dialog__problem" role="alert">
              {problem}
            </p>
          )}
          <div className="dialog__actions">
            <AlertDialog.Cancel className="text-button" disabled={working}>
              Keep it
            </AlertDialog.Cancel>
            <button type="button" className="danger-button" disabled={working} onClick={forget}>
              Forget engine
            </button>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

/** Settings, Advanced: "Use a bigger model on another computer". */
export function RemoteSettings() {
  const [remote, setRemote] = useState<RemoteView | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [loadProblem, setLoadProblem] = useState<string | null>(null);
  const [replacing, setReplacing] = useState(false);
  const [note, setNote] = useState("");
  const heading = useId();

  const load = useCallback(() => {
    commands.remoteStatus().then(
      (r) => {
        setRemote(r);
        setLoaded(true);
        setLoadProblem(null);
      },
      (e: unknown) => {
        setLoaded(true);
        setLoadProblem(errorText(e));
      },
    );
  }, []);

  useEffect(load, [load]);

  return (
    <div className="settings-sub remote" aria-labelledby={heading} role="group">
      <h3 className="settings-sub__title" id={heading}>
        Use a bigger model on another computer
      </h3>
      <p className="settings-sub__lead">
        {APP_NAME} can send a page&rsquo;s messages to a bigger model running on another computer,
        such as a free Kaggle notebook with a graphics card. It is only used on pages where you
        choose it, and a new page always starts on this computer.
      </p>
      <ul className="remote__facts">
        <li>Replies are made on that computer, not this one.</li>
        <li>
          Your messages travel there over the internet. The tunnel provider and the host of that
          computer (for Kaggle, Google) can technically see them.
        </li>
        <li>Your pages stay stored, encrypted, on this computer.</li>
      </ul>

      <h4 className="remote__steps-title">Start the engine on Kaggle</h4>
      <ol className="remote__steps">
        <li>Copy the Nart notebook to your Kaggle account.</li>
        <li>In its settings, turn on GPU T4 x2 and internet.</li>
        <li>Press Run all, then paste the connection code it prints below.</li>
      </ol>
      <p className="setting__help">
        The full guide is <span className="remote__path">remote/kaggle/README.md</span> in{" "}
        {APP_NAME}
        &rsquo;s source. A Kaggle session stops after a few hours; start it again for a new code.
      </p>

      {!loaded ? (
        <p className="settings-note" aria-busy="true">
          Checking for a saved engine…
        </p>
      ) : loadProblem !== null ? (
        <div className="settings-problem" role="alert">
          <p>{loadProblem}</p>
          <button type="button" className="secondary-button" onClick={load}>
            Try again
          </button>
        </div>
      ) : remote === null ? (
        <CodeForm
          replacing={null}
          onConnected={(v) => {
            setRemote(v);
            setNote("Connected. Choose it for a page under that page's message box.");
          }}
        />
      ) : (
        <div className="remote-engine">
          <dl className="remote-engine__facts">
            <div>
              <dt>Engine</dt>
              <dd>{remote.label}</dd>
            </div>
            <div>
              <dt>Model</dt>
              <dd className="remote-engine__model">{remote.model}</dd>
            </div>
            <div>
              <dt>Memory</dt>
              <dd>{remote.context.toLocaleString()} tokens</dd>
            </div>
            <div>
              <dt>Status</dt>
              <dd>{reachability(remote)}</dd>
            </div>
          </dl>
          {remote.lanHttpWarning && (
            <p className="remote-warning" role="note">
              {LAN_WARNING}
            </p>
          )}
          {replacing ? (
            <CodeForm
              replacing={remote}
              onCancel={() => {
                setReplacing(false);
              }}
              onConnected={(v) => {
                setRemote(v);
                setReplacing(false);
                setNote("Connected to the new engine.");
              }}
            />
          ) : (
            <div className="settings-actions">
              <button
                type="button"
                className="secondary-button"
                onClick={() => {
                  setNote("");
                  setReplacing(true);
                }}
              >
                Use a new code
              </button>
              <Forget
                onForgotten={() => {
                  setRemote(null);
                  setNote("Forgotten. Its address and key are gone from this computer.");
                }}
              />
            </div>
          )}
        </div>
      )}
      <p className="settings-note" role="status">
        {note}
      </p>
    </div>
  );
}
