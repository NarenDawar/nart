import * as AlertDialog from "@radix-ui/react-alert-dialog";
import { open } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  commands,
  type InstalledView,
  type LibraryEntry,
  type LibraryView,
} from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { Icon } from "../../icons";
import { formatBytes } from "../first-run/format";
import { DownloadProgress, TooBigConfirm } from "./DownloadParts";
import { FitLine, lastUsedText } from "./FitBadge";
import { HfSearch } from "./HfSearch";
import { useDownload } from "./useDownload";
import "./library.css";

type Download = ReturnType<typeof useDownload>;

function DeleteModel({ model, onDeleted }: { model: InstalledView; onDeleted: () => void }) {
  const [openDialog, setOpenDialog] = useState(false);
  const [working, setWorking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  const confirm = async () => {
    setWorking(true);
    setProblem(null);
    try {
      await commands.deleteModel(model.id);
      setOpenDialog(false);
      onDeleted();
    } catch (e) {
      setProblem(errorText(e));
    } finally {
      setWorking(false);
    }
  };

  return (
    <AlertDialog.Root
      open={openDialog}
      onOpenChange={(next) => {
        if (working) return;
        setOpenDialog(next);
        if (!next) setProblem(null);
      }}
    >
      <AlertDialog.Trigger
        className="icon-button"
        aria-label={`Delete ${model.name}`}
        title={model.isDefault ? "The default model can't be deleted" : "Delete"}
        disabled={model.isDefault}
      >
        <Icon.Trash />
      </AlertDialog.Trigger>
      <AlertDialog.Portal>
        <AlertDialog.Overlay className="dialog__overlay" />
        <AlertDialog.Content className="dialog">
          <AlertDialog.Title className="dialog__title">Delete {model.name}?</AlertDialog.Title>
          <AlertDialog.Description className="dialog__body">
            Its file ({formatBytes(model.sizeBytes)}) is removed from this computer. Pages that use
            it stay, and open read-only until you pick another model for them. You can download it
            again later.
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
            <button
              type="button"
              className="danger-button"
              disabled={working}
              onClick={() => void confirm()}
            >
              Delete model
            </button>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

function InstalledRow({
  model,
  onChanged,
  onProblem,
}: {
  model: InstalledView;
  onChanged: () => void;
  onProblem: (message: string | null) => void;
}) {
  const [working, setWorking] = useState(false);

  const makeDefault = async () => {
    setWorking(true);
    onProblem(null);
    try {
      await commands.setDefaultModel(model.id);
      onChanged();
    } catch (e) {
      onProblem(errorText(e));
    } finally {
      setWorking(false);
    }
  };

  return (
    <li className="lib-row" data-default={model.isDefault}>
      <div className="lib-row__main">
        <p className="lib-row__name">
          {model.name}
          {model.isDefault && <span className="lib-tag">Default</span>}
        </p>
        <p className="lib-row__meta">
          <span>
            {formatBytes(model.sizeBytes + (model.addonReady ? (model.addonBytes ?? 0) : 0))} on
            disk
          </span>
          {model.seesPictures && <span>Sees pictures</span>}
          <span>{lastUsedText(model.lastUsed)}</span>
          {model.quant !== null && <span>{model.quant}</span>}
        </p>
        {!model.filePresent && (
          <p className="lib-warning">
            Its file is missing from the model folder. Download it again, or delete it from this
            list.
          </p>
        )}
      </div>
      <div className="lib-row__action">
        {!model.isDefault && model.filePresent && (
          <button
            type="button"
            className="quiet-button lib-button"
            aria-label={`Set ${model.name} as default`}
            disabled={working}
            onClick={() => void makeDefault()}
          >
            Set as default
          </button>
        )}
        <DeleteModel model={model} onDeleted={onChanged} />
      </div>
    </li>
  );
}

function CatalogRow({ entry, download }: { entry: LibraryEntry; download: Download }) {
  const [confirming, setConfirming] = useState(false);
  const downloadButton = useRef<HTMLButtonElement>(null);
  const backToButton = useRef(false);
  // After Cancel, focus goes back to the Download button it came from.
  useEffect(() => {
    if (!confirming && backToButton.current) {
      backToButton.current = false;
      downloadButton.current?.focus();
    }
  }, [confirming]);
  const { model } = entry;
  const mine = download.state?.modelId === model.id ? download.state : null;

  const start = () => {
    setConfirming(false);
    void download.begin({
      modelId: model.id,
      name: model.name,
      sizeBytes: model.sizeBytes,
      run: () => commands.downloadLibraryModel(model.id),
    });
  };

  return (
    <li className="lib-row lib-row--catalog">
      <div className="lib-row__main">
        <p className="lib-row__name">
          {model.name}
          {model.seesPictures && <span className="lib-tag">Sees pictures</span>}
        </p>
        <p className="lib-row__blurb">{model.blurb}</p>
        <p className="lib-row__meta">
          <span>{formatBytes(model.sizeBytes)}</span>
          <span>License: {model.license}</span>
          <FitLine
            fit={entry.badge}
            label={entry.badgeLabel}
            tokensPerSec={entry.estTokensPerSec}
          />
        </p>
      </div>
      <div className="lib-row__action">
        {entry.installed ? (
          <span className="lib-installed">
            <Icon.Check size={14} />
            Installed
          </span>
        ) : (
          <button
            ref={downloadButton}
            type="button"
            className="secondary-button lib-button"
            aria-label={`Download ${model.name}`}
            disabled={download.busy || confirming || mine !== null}
            onClick={() => {
              if (entry.badge === "too_big") setConfirming(true);
              else start();
            }}
          >
            <Icon.Download size={15} />
            Download
          </button>
        )}
      </div>
      {confirming && (
        <div className="lib-row__wide">
          <TooBigConfirm
            name={model.name}
            onConfirm={start}
            onCancel={() => {
              backToButton.current = true;
              setConfirming(false);
            }}
          />
        </div>
      )}
      {mine !== null && (
        <div className="lib-row__wide">
          <DownloadProgress
            state={mine}
            onPause={download.pause}
            onResume={download.resume}
            onDiscard={() => void download.discard()}
          />
        </div>
      )}
    </li>
  );
}

function ModelFolder({ dir, onMoved }: { dir: string; onMoved: () => void }) {
  const [moving, setMoving] = useState(false);
  const [note, setNote] = useState("");
  const [problem, setProblem] = useState<string | null>(null);

  const change = async () => {
    setProblem(null);
    setNote("");
    let picked: string | string[] | null;
    try {
      picked = await open({ directory: true, title: "Choose a folder for your models" });
    } catch (e) {
      setProblem(errorText(e));
      return;
    }
    if (typeof picked !== "string") return;
    setMoving(true);
    try {
      const saved = await commands.setModelDir(picked);
      setNote(`Your models are now in ${saved}.`);
      onMoved();
    } catch (e) {
      setProblem(errorText(e));
    } finally {
      setMoving(false);
    }
  };

  return (
    <div className="settings-sub">
      <h3 className="settings-sub__title">Model folder</h3>
      <p className="settings-sub__lead">
        Each model is one file in this folder. Changing it moves the files there. The model stops
        while they move and starts again afterwards.
      </p>
      <p className="lib-path">{dir}</p>
      <div className="settings-actions">
        <button
          type="button"
          className="secondary-button"
          disabled={moving}
          onClick={() => void change()}
        >
          {moving ? "Moving your models" : "Change folder"}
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
  );
}

function LibrarySkeleton() {
  return (
    <div className="settings-skeleton" aria-busy="true" aria-label="Reading your models">
      <div className="settings-skeleton__line" />
      <div className="settings-skeleton__line settings-skeleton__line--short" />
      <div className="settings-skeleton__card" />
    </div>
  );
}

/** Settings, Models: what is installed, what can be downloaded, and where it lives. */
export function Library() {
  const [view, setView] = useState<LibraryView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [rowProblem, setRowProblem] = useState<string | null>(null);

  const load = useCallback(() => {
    commands.libraryView().then(
      (v) => {
        setView(v);
        setError(null);
      },
      (e: unknown) => {
        setError(errorText(e));
      },
    );
  }, []);

  useEffect(load, [load]);
  const nameFor = useCallback(
    (id: string) => view?.catalog.find((c) => c.model.id === id)?.model.name ?? null,
    [view],
  );
  const download = useDownload(load, nameFor);

  if (view === null) {
    return error === null ? (
      <LibrarySkeleton />
    ) : (
      <div className="setup-problem" role="alert">
        <p>{error}</p>
        <button type="button" className="secondary-button" onClick={load}>
          Try again
        </button>
      </div>
    );
  }

  const running = download.busy ? download.state : null;

  return (
    <div className="library">
      <div className="settings-sub settings-sub--first">
        <h3 className="settings-sub__title">On this computer</h3>
        {view.installed.length === 0 ? (
          <p className="settings-sub__lead">
            No models yet. Download one from the list below to start writing.
          </p>
        ) : (
          <ul className="lib-list" aria-label="Installed models">
            {view.installed.map((m) => (
              <InstalledRow key={m.id} model={m} onChanged={load} onProblem={setRowProblem} />
            ))}
          </ul>
        )}
        {rowProblem !== null && (
          <p className="settings-problem" role="alert">
            {rowProblem}
          </p>
        )}
        <p className="lib-quiet lib-quiet--spaced">
          New pages start with the default model. The default model can&rsquo;t be deleted, so set
          another model as the default first. A model also can&rsquo;t be deleted while a page is
          writing a reply with it.
        </p>
      </div>

      <div className="settings-sub">
        <h3 className="settings-sub__title">More models</h3>
        <p className="settings-sub__lead">
          Each one is checked to work with this app. The label says how well it would run on this
          PC. A download goes online, and shows in the network log.
        </p>
        {running !== null && (
          <p className="lib-quiet lib-quiet--spaced" role="status">
            One download at a time: {running.name} is downloading. The others can start when it
            finishes.
          </p>
        )}
        <ul className="lib-list" aria-label="Models you can download">
          {view.catalog.map((e) => (
            <CatalogRow key={e.model.id} entry={e} download={download} />
          ))}
        </ul>
      </div>

      <ModelFolder dir={view.modelDir} onMoved={load} />
      <HfSearch download={download} />
    </div>
  );
}
