import * as AlertDialog from "@radix-ui/react-alert-dialog";
import { useCallback, useEffect, useId, useState } from "react";
import { commands, events, type ConnectionView } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { Icon } from "../../icons";
import { Switch } from "../settings/Switch";
import { AddConnection, ConfirmConnectionDialog } from "./AddConnection";
import "./connections.css";

const HELP =
  'Connections let the model use other programs on this computer through MCP, the same servers Claude Desktop and Cursor use. Each one runs with your permissions and may use the internet, so only add programs you trust. Nart asks before every use unless you choose "Always allow".';

function statusWord(status: ConnectionView["status"]): string {
  switch (status.kind) {
    case "ready":
      return "Ready";
    case "starting":
      return "Starting…";
    case "failed":
      return "Didn't start";
    case "stopped":
      return "Off";
  }
}

function ConnectionRow({
  connection,
  onChanged,
  onProblem,
  onReview,
  onRemove,
}: {
  connection: ConnectionView;
  onChanged: () => void;
  onProblem: (message: string) => void;
  onReview: (connection: ConnectionView) => void;
  onRemove: (connection: ConnectionView) => void;
}) {
  const [toolsOpen, setToolsOpen] = useState(false);
  const panelId = useId();
  const count = connection.tools.length;
  const meta = `${String(count)} ${count === 1 ? "tool" : "tools"} · about ${String(connection.tokenEstimate)} tokens per message${connection.tokenEstimate > 1500 ? " · large for small models" : ""}`;

  const act = async (call: Promise<unknown>) => {
    try {
      await call;
      onChanged();
    } catch (e) {
      onProblem(errorText(e));
    }
  };

  return (
    <div className="conn">
      <div className="conn__head">
        <span className="conn__name">{connection.name}</span>
        <span className="conn__status" data-kind={connection.status.kind}>
          <span className="conn__dot" aria-hidden="true" />
          <span>{statusWord(connection.status)}</span>
        </span>
        <div className="conn__right">
          {connection.confirmed ? (
            <div className="conn__switch">
              <Switch
                label="On"
                help=""
                checked={connection.enabled}
                onChange={(on) => {
                  void act(commands.setConnectionEnabled(connection.id, on));
                }}
              />
            </div>
          ) : (
            <button
              type="button"
              className="text-button text-button--primary"
              onClick={() => {
                onReview(connection);
              }}
            >
              Review and run
            </button>
          )}
        </div>
      </div>
      <p className="conn__meta">{meta}</p>
      {connection.status.kind === "failed" && (
        <p className="conn__failed">{connection.status.message}</p>
      )}
      <button
        type="button"
        className="thought__toggle conn__toggle"
        aria-expanded={toolsOpen}
        aria-controls={panelId}
        onClick={() => {
          setToolsOpen((v) => !v);
        }}
      >
        <Icon.ChevronRight size={14} className="thought__chevron" />
        <span>Tools and settings</span>
      </button>
      {toolsOpen && (
        <div className="conn__details" id={panelId}>
          <ul className="conn__tools">
            {connection.tools.map((tool) => (
              <li className="conn__tool" key={tool.name}>
                <div className="conn__tool-head">
                  <input
                    type="checkbox"
                    role="switch"
                    className="switch"
                    aria-label={`Turn ${tool.name} on`}
                    checked={tool.enabled}
                    onChange={(e) => {
                      void act(
                        commands.setConnectionTool(connection.id, tool.name, e.target.checked),
                      );
                    }}
                  />
                  <code className="conn__tool-name">{tool.name}</code>
                  {tool.alwaysAllowed && (
                    <>
                      <span className="conn__chip">Always allowed</span>
                      <button
                        type="button"
                        className="text-button conn__ask-again"
                        onClick={() => {
                          void act(commands.setToolAlwaysAllow(connection.id, tool.name, false));
                        }}
                      >
                        Ask again
                      </button>
                    </>
                  )}
                </div>
                <p className="conn__tool-desc">{tool.description}</p>
              </li>
            ))}
          </ul>
          <pre className="conn__command">{connection.commandLine}</pre>
          <div className="conn__actions">
            <button
              type="button"
              className="text-button"
              onClick={() => {
                void act(commands.restartConnection(connection.id));
              }}
            >
              Restart
            </button>
            <button
              type="button"
              className="text-button"
              onClick={() => {
                onRemove(connection);
              }}
            >
              Remove
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

function RemoveConnectionDialog({
  connection,
  onClose,
  onRemoved,
}: {
  connection: ConnectionView | null;
  onClose: () => void;
  onRemoved: () => void;
}) {
  const [working, setWorking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  const remove = async () => {
    if (connection === null || working) return;
    setWorking(true);
    setProblem(null);
    try {
      await commands.removeConnection(connection.id);
      setWorking(false);
      onRemoved();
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
          <AlertDialog.Title className="dialog__title">
            Remove {connection?.name}?
          </AlertDialog.Title>
          <AlertDialog.Description className="dialog__body">
            Nart stops it and forgets its settings. The program itself stays installed.
          </AlertDialog.Description>
          {problem !== null && (
            <p className="dialog__problem" role="alert">
              {problem}
            </p>
          )}
          <div className="dialog__actions">
            <AlertDialog.Cancel className="text-button" disabled={working}>
              Cancel
            </AlertDialog.Cancel>
            <button
              type="button"
              className="danger-button"
              disabled={working}
              onClick={() => {
                void remove();
              }}
            >
              Remove
            </button>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

/** Subscribes to connection status changes when the event exists. */
function listenConnectionsStatus(onStatus: () => void): Promise<() => void> | null {
  const source: unknown = events.connectionsStatus;
  if (typeof source !== "object" || source === null || !("listen" in source)) return null;
  const listen = source.listen;
  if (typeof listen !== "function") return null;
  return (listen as (cb: () => void) => Promise<() => void>)(onStatus);
}

/** Settings → Connections: add, confirm, list, switch, remove MCP programs. */
export function Connections() {
  const [connections, setConnections] = useState<ConnectionView[] | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [confirming, setConfirming] = useState<ConnectionView | null>(null);
  const [removing, setRemoving] = useState<ConnectionView | null>(null);

  const load = useCallback(() => {
    if (typeof commands.listConnections !== "function") return;
    void (async () => {
      try {
        const list: unknown = await commands.listConnections();
        if (Array.isArray(list)) {
          setConnections(list as ConnectionView[]);
          setProblem(null);
        }
      } catch (e) {
        setProblem(errorText(e));
      }
    })();
  }, []);

  useEffect(() => {
    load();
    const unlisten = listenConnectionsStatus(load);
    return () => {
      if (unlisten !== null) {
        void unlisten
          .then((stop) => {
            stop();
          })
          .catch(() => undefined);
      }
    };
  }, [load]);

  return (
    <div className="connections">
      <p className="setting__help">{HELP}</p>
      {problem !== null && (
        <p className="settings-problem" role="alert">
          {problem}
        </p>
      )}
      {connections !== null && connections.length === 0 && (
        <p className="conn-empty">No connections yet.</p>
      )}
      {connections?.map((connection) => (
        <ConnectionRow
          key={connection.id}
          connection={connection}
          onChanged={load}
          onProblem={(message) => {
            setProblem(message);
          }}
          onReview={(item) => {
            setConfirming(item);
          }}
          onRemove={(item) => {
            setRemoving(item);
          }}
        />
      ))}
      <div className="connections__add">
        <button
          type="button"
          className="text-button text-button--primary"
          onClick={() => {
            setAdding(true);
          }}
        >
          Add a connection
        </button>
      </div>
      <AddConnection open={adding} onOpenChange={setAdding} onChanged={load} />
      <ConfirmConnectionDialog
        key={confirming?.id ?? "none"}
        connection={confirming}
        onClose={() => {
          setConfirming(null);
        }}
        onConfirmed={() => {
          load();
        }}
      />
      <RemoveConnectionDialog
        key={removing?.id ?? "none"}
        connection={removing}
        onClose={() => {
          setRemoving(null);
        }}
        onRemoved={load}
      />
    </div>
  );
}
