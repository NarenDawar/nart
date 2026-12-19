import * as AlertDialog from "@radix-ui/react-alert-dialog";
import { useId, useState } from "react";
import { commands, type ConnectionView, type ServerSpec } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { Icon } from "../../icons";
import "./connections.css";

/** The warning shown before the first run of a connection. */
export const RUN_WARNING =
  "It runs with your permissions and may use the internet. Only run programs you trust.";

const PASTE_PLACEHOLDER =
  '{"mcpServers": {"files": {"command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "C:\\\\Users\\\\you\\\\Documents"]}}}';

/**
 * The confirm step for one saved connection: shows the exact command line and
 * starts it only when the person chooses Run it.
 */
export function ConfirmConnectionDialog({
  connection,
  onClose,
  onConfirmed,
}: {
  /** The connection being confirmed, or null when the dialog is closed. */
  connection: ConnectionView | null;
  onClose: () => void;
  onConfirmed?: (view: ConnectionView) => void;
}) {
  const [working, setWorking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  const run = async () => {
    if (connection === null || working) return;
    setWorking(true);
    setProblem(null);
    try {
      const view = await commands.confirmConnection(connection.id);
      setWorking(false);
      onConfirmed?.(view);
      onClose();
    } catch (e) {
      setWorking(false);
      setProblem(errorText(e));
    }
  };

  return (
    <AlertDialog.Root
      open={connection !== null}
      onOpenChange={(open) => {
        if (working) return;
        if (!open) {
          setProblem(null);
          onClose();
        }
      }}
    >
      <AlertDialog.Portal>
        <AlertDialog.Overlay className="dialog__overlay" />
        <AlertDialog.Content className="dialog">
          <AlertDialog.Title className="dialog__title">Run {connection?.name}?</AlertDialog.Title>
          <AlertDialog.Description asChild>
            <div className="dialog__body">
              <p>Nart will run this on your computer:</p>
              <pre className="conn__command">{connection?.commandLine}</pre>
              <p>{RUN_WARNING}</p>
            </div>
          </AlertDialog.Description>
          {problem !== null && (
            <p className="dialog__problem" role="alert">
              {problem}
            </p>
          )}
          <div className="dialog__actions">
            <AlertDialog.Cancel className="text-button" disabled={working}>
              Not now
            </AlertDialog.Cancel>
            <button
              type="button"
              className="primary-button"
              disabled={working}
              onClick={() => {
                void run();
              }}
            >
              Run it
            </button>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

/** Add a connection by pasting a config or filling in the fields, then confirm each new one. */
export function AddConnection({
  open,
  onOpenChange,
  onChanged,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** The saved list changed; reload it. */
  onChanged?: () => void;
}) {
  const pasteId = useId();
  const nameId = useId();
  const commandId = useId();
  const argsId = useId();
  const envId = useId();
  const [paste, setPaste] = useState("");
  const [fillOpen, setFillOpen] = useState(false);
  const [name, setName] = useState("");
  const [command, setCommand] = useState("");
  const [argsText, setArgsText] = useState("");
  const [envText, setEnvText] = useState("");
  const [working, setWorking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [pending, setPending] = useState<ConnectionView[]>([]);

  const resetForm = () => {
    setPaste("");
    setName("");
    setCommand("");
    setArgsText("");
    setEnvText("");
    setFillOpen(false);
  };

  const submit = async () => {
    if (working) return;
    setProblem(null);
    setWorking(true);
    try {
      let specs: ServerSpec[];
      if (paste.trim() !== "") {
        specs = await commands.parseConnections(paste);
      } else {
        const env: Record<string, string> = {};
        for (const line of envText.split(/\r?\n/)) {
          if (line.trim() === "") continue;
          const at = line.indexOf("=");
          if (at < 0) {
            setProblem("Each environment line needs KEY=value.");
            return;
          }
          env[line.slice(0, at).trim()] = line.slice(at + 1);
        }
        const args = argsText
          .split(/\r?\n/)
          .map((line) => line.trim())
          .filter((line) => line !== "");
        specs = [{ name: name.trim(), command: command.trim(), args, env }];
      }
      const views = await commands.addConnections(specs);
      resetForm();
      onChanged?.();
      onOpenChange(false);
      setPending(views);
    } catch (e) {
      setProblem(errorText(e));
    } finally {
      setWorking(false);
    }
  };

  return (
    <>
      <AlertDialog.Root
        open={open}
        onOpenChange={(next) => {
          if (working) return;
          if (!next) setProblem(null);
          onOpenChange(next);
        }}
      >
        <AlertDialog.Portal>
          <AlertDialog.Overlay className="dialog__overlay" />
          <AlertDialog.Content className="dialog conn-dialog" aria-describedby={undefined}>
            <AlertDialog.Title className="dialog__title">Add a connection</AlertDialog.Title>
            <div className="conn-form">
              <label className="conn-field" htmlFor={pasteId}>
                Paste a config
              </label>
              <textarea
                id={pasteId}
                className="conn-textarea conn-field__mono"
                rows={10}
                spellCheck={false}
                placeholder={PASTE_PLACEHOLDER}
                value={paste}
                disabled={working}
                onChange={(e) => {
                  setPaste(e.target.value);
                  setProblem(null);
                }}
              />
              <button
                type="button"
                className="thought__toggle conn__toggle"
                aria-expanded={fillOpen}
                onClick={() => {
                  setFillOpen((v) => !v);
                }}
              >
                <Icon.ChevronRight size={14} className="thought__chevron" />
                <span>Or fill it in</span>
              </button>
              {fillOpen && (
                <div className="conn-form__fields">
                  <label className="conn-field" htmlFor={nameId}>
                    Name
                  </label>
                  <input
                    id={nameId}
                    className="conn-input"
                    spellCheck={false}
                    value={name}
                    disabled={working}
                    onChange={(e) => {
                      setName(e.target.value);
                      setProblem(null);
                    }}
                  />
                  <label className="conn-field" htmlFor={commandId}>
                    Command
                  </label>
                  <input
                    id={commandId}
                    className="conn-input"
                    spellCheck={false}
                    value={command}
                    disabled={working}
                    onChange={(e) => {
                      setCommand(e.target.value);
                      setProblem(null);
                    }}
                  />
                  <label className="conn-field" htmlFor={argsId}>
                    Arguments
                  </label>
                  <textarea
                    id={argsId}
                    className="conn-textarea"
                    rows={3}
                    spellCheck={false}
                    value={argsText}
                    disabled={working}
                    onChange={(e) => {
                      setArgsText(e.target.value);
                      setProblem(null);
                    }}
                  />
                  <label className="conn-field" htmlFor={envId}>
                    Environment
                  </label>
                  <textarea
                    id={envId}
                    className="conn-textarea conn-field__mono"
                    rows={3}
                    spellCheck={false}
                    value={envText}
                    disabled={working}
                    onChange={(e) => {
                      setEnvText(e.target.value);
                      setProblem(null);
                    }}
                  />
                </div>
              )}
              {problem !== null && (
                <p className="settings-problem" role="alert">
                  {problem}
                </p>
              )}
            </div>
            <div className="dialog__actions">
              <AlertDialog.Cancel className="text-button" disabled={working}>
                Cancel
              </AlertDialog.Cancel>
              <button
                type="button"
                className="primary-button"
                disabled={working}
                onClick={() => {
                  void submit();
                }}
              >
                Continue
              </button>
            </div>
          </AlertDialog.Content>
        </AlertDialog.Portal>
      </AlertDialog.Root>
      <ConfirmConnectionDialog
        key={pending[0]?.id ?? "none"}
        connection={pending[0] ?? null}
        onClose={() => {
          setPending((cur) => cur.slice(1));
        }}
        onConfirmed={() => {
          onChanged?.();
        }}
      />
    </>
  );
}
