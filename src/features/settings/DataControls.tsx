import * as AlertDialog from "@radix-ui/react-alert-dialog";
import { open } from "@tauri-apps/plugin-dialog";
import { useState } from "react";
import { APP_NAME } from "../../brand";
import { commands, type ExportFormat } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

/** What the person types to confirm deleting everything. */
export const DELETE_WORD = "DELETE";

function DeleteAll({ onDeleted }: { onDeleted: (notice: string | null) => void }) {
  const [openDialog, setOpenDialog] = useState(false);
  const [typed, setTyped] = useState("");
  const [alsoModels, setAlsoModels] = useState(false);
  const [working, setWorking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const ready = typed.trim() === DELETE_WORD && !working;

  const reset = () => {
    setTyped("");
    setAlsoModels(false);
    setProblem(null);
  };

  const confirm = () => {
    if (!ready) return;
    setWorking(true);
    setProblem(null);
    const finished = (notice: string | null) => {
      setWorking(false);
      setOpenDialog(false);
      reset();
      onDeleted(notice);
    };
    commands.deleteAllData(alsoModels).then(
      (outcome) => {
        finished(outcome.notice);
      },
      (e: unknown) => {
        // "wiped": the old pages are gone (or cannot be trusted) even though
        // it did not finish, so the screens must start over and say so.
        if (typeof e === "object" && e !== null && (e as { kind?: unknown }).kind === "wiped") {
          finished(errorText(e));
          return;
        }
        setProblem(errorText(e));
        setWorking(false);
      },
    );
  };

  return (
    <AlertDialog.Root
      open={openDialog}
      onOpenChange={(next) => {
        // Not while it is working: the delete cannot be taken back midway.
        if (working) return;
        setOpenDialog(next);
        if (!next) reset();
      }}
    >
      <AlertDialog.Trigger className="danger-button settings-danger">
        Delete all data
      </AlertDialog.Trigger>
      <AlertDialog.Portal>
        <AlertDialog.Overlay className="dialog__overlay" />
        <AlertDialog.Content className="dialog">
          <AlertDialog.Title className="dialog__title">Delete all data?</AlertDialog.Title>
          <AlertDialog.Description className="dialog__body">
            Every page, the network log and the key that unlocks them will be erased from this
            computer. This cannot be undone.
          </AlertDialog.Description>
          <label className="dialog__check">
            <input
              type="checkbox"
              checked={alsoModels}
              disabled={working}
              onChange={(e) => {
                setAlsoModels(e.target.checked);
              }}
            />
            <span>Also delete downloaded models</span>
          </label>
          <p className="dialog__hint">
            Leave it unticked and the models stay, so you will not need to download them again.
          </p>
          <label className="dialog__label" htmlFor="delete-word">
            Type {DELETE_WORD} to confirm
          </label>
          <input
            id="delete-word"
            className="fresh__input"
            type="text"
            autoComplete="off"
            spellCheck={false}
            value={typed}
            disabled={working}
            onChange={(e) => {
              setTyped(e.target.value);
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") confirm();
            }}
          />
          {problem !== null && (
            <p className="dialog__problem" role="alert">
              {problem}
            </p>
          )}
          <div className="dialog__actions">
            <AlertDialog.Cancel className="text-button" disabled={working}>
              Keep my data
            </AlertDialog.Cancel>
            <button type="button" className="danger-button" disabled={!ready} onClick={confirm}>
              Delete everything
            </button>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

/** Export everything, and delete everything. */
export function DataControls({ onDeleted }: { onDeleted: (notice: string | null) => void }) {
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const [problem, setProblem] = useState<string | null>(null);

  const exportAll = async (format: ExportFormat) => {
    setProblem(null);
    setNote("");
    let dir: string | null;
    try {
      dir = await open({ directory: true, title: "Choose where to save your pages" });
    } catch (e) {
      setProblem(errorText(e));
      return;
    }
    if (typeof dir !== "string") return;
    setBusy(true);
    try {
      const r = await commands.exportAll(format, dir);
      setNote(
        r.count === 0
          ? "There were no pages to export."
          : `Saved ${String(r.count)} ${r.count === 1 ? "page" : "pages"} to ${r.folder}.`,
      );
    } catch (e) {
      setProblem(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="data-controls">
      <div className="settings-sub">
        <h3 className="settings-sub__title">Export</h3>
        <p className="settings-sub__lead">
          Save a copy of your pages as files. Markdown reads well in any text editor and keeps each
          page as you see it. JSON keeps everything, including other versions of replies and the
          text of attached files. To export a single page, open its menu in the page list.
        </p>
        <p className="settings-sub__lead settings-sub__lead--strong">
          Exported files are not encrypted. Anyone who can open the folder can read them.
        </p>
        <div className="settings-actions">
          <button
            type="button"
            className="secondary-button"
            disabled={busy}
            onClick={() => void exportAll("markdown")}
          >
            Export all as Markdown
          </button>
          <button
            type="button"
            className="secondary-button"
            disabled={busy}
            onClick={() => void exportAll("json")}
          >
            Export all as JSON
          </button>
        </div>
        <p className="settings-note" role="status">
          {note}
        </p>
        {problem !== null && (
          <p className="settings-problem" role="alert">
            {problem}
          </p>
        )}
      </div>

      <div className="settings-sub">
        <h3 className="settings-sub__title">Delete all data</h3>
        <p className="settings-sub__lead">
          Removes every page, the network log and the key that unlocks them from this computer. If
          you keep your models, {APP_NAME} opens with an empty notebook. If you delete them too, it
          goes back to setup. This cannot be undone.
        </p>
        <div className="settings-actions">
          <DeleteAll onDeleted={onDeleted} />
        </div>
      </div>
    </div>
  );
}
