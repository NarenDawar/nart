import { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { commands, events, type IndexStatus, type Project } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { useSearchModel } from "./useSearchModel";

/** What the folder is for, said once above the controls. */
const HELP =
  "Nart reads the text files in this folder so pages in this project can use them. Nothing in the folder is changed. What Nart reads stays on this computer, unless a page uses an engine on another computer.";

function megabytes(bytes: number): string {
  return `${String(Math.ceil(bytes / 1_000_000))} MB`;
}

function lastChecked(seconds: number): string {
  return new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" }).format(
    new Date(seconds * 1000),
  );
}

/**
 * A project's folder: choose it, see the index being built, and download the
 * one-time search model that makes meaning search work.
 */
export function FolderSection({
  project,
  onChanged,
}: {
  project: Project;
  onChanged: (p: Project) => void;
}) {
  const [loaded, setLoaded] = useState<{ key: string; status: IndexStatus } | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  const search = useSearchModel();
  const folder = project.folder;
  const key = `${String(project.id)}:${folder ?? ""}`;
  const status = loaded !== null && loaded.key === key ? loaded.status : null;

  useEffect(() => {
    let active = true;
    commands.projectIndexStatus(project.id).then(
      (s) => {
        if (active) setLoaded({ key, status: s });
      },
      (e: unknown) => {
        if (active) setProblem(errorText(e));
      },
    );
    const unlisten = events.ragProgress.listen((e) => {
      if (!active) return;
      if (e.payload.projectId === project.id) setLoaded({ key, status: e.payload });
    });
    return () => {
      active = false;
      void unlisten.then((stop) => {
        stop();
      });
    };
  }, [project.id, key]);

  // The download finishing is the moment the meaning pass can start.
  useEffect(() => {
    if (folder === null) return;
    const unlisten = events.ragSearchModelDownload.listen((e) => {
      if (e.payload.state === "done") {
        void commands.indexProject(project.id);
      }
    });
    return () => {
      void unlisten.then((stop) => {
        stop();
      });
    };
  }, [project.id, folder]);

  const choose = useCallback(() => {
    setProblem(null);
    void open({ directory: true, title: "Choose the project's folder" }).then(
      (picked) => {
        if (picked === null) return;
        setWorking(true);
        commands
          .setProjectFolder(project.id, picked)
          .then(
            (p) => {
              onChanged(p);
            },
            (e: unknown) => {
              setProblem(errorText(e));
            },
          )
          .finally(() => {
            setWorking(false);
          });
      },
      (e: unknown) => {
        setProblem(errorText(e));
      },
    );
  }, [project.id, onChanged]);

  const remove = useCallback(() => {
    setProblem(null);
    setWorking(true);
    commands
      .setProjectFolder(project.id, null)
      .then(
        (p) => {
          onChanged(p);
        },
        (e: unknown) => {
          setProblem(errorText(e));
        },
      )
      .finally(() => {
        setWorking(false);
      });
  }, [project.id, onChanged]);

  const check = useCallback(() => {
    setProblem(null);
    commands.indexProject(project.id).catch((e: unknown) => {
      setProblem(errorText(e));
    });
  }, [project.id]);

  const running = status?.running ?? false;
  const reading = status !== null && status.filesTotal > 0 && status.filesDone < status.filesTotal;

  let line: string | null = null;
  if (status !== null) {
    if (running) {
      line = reading
        ? `Reading files: ${String(status.filesDone)} of ${String(status.filesTotal)}`
        : `Adding meaning search: ${String(status.vectors)} of ${String(status.chunks)} passages`;
    } else if (status.indexedFiles > 0) {
      const skipped = status.skippedFiles
        ? `, ${String(status.skippedFiles)} skipped (not text or too large)`
        : "";
      const left = status.leftOut
        ? `, ${String(status.leftOut)} left out (the folder is over the limit)`
        : "";
      line = `${String(status.indexedFiles)} files ready to search${skipped}${left}.`;
    } else if (status.problem === null && folder !== null) {
      line = "No readable files found yet.";
    }
  }

  const indexedAt = status?.indexedAt ?? project.indexedAt;
  const model = search.status;
  const progress = search.progress;
  const downloading = progress?.state === "running" || (model?.downloading ?? false);
  const downloaded = progress?.downloaded ?? 0;
  const total = progress?.total ?? null;
  const pct = total !== null && total > 0 ? Math.round((downloaded / total) * 100) : 0;

  return (
    <>
      <h3 className="project__sub">Folder</h3>
      <p className="setting__help">{HELP}</p>

      {folder === null ? (
        <div className="project__folder-row">
          <p className="setting__help">No folder yet.</p>
          <button type="button" className="secondary-button" disabled={working} onClick={choose}>
            Choose folder&hellip;
          </button>
        </div>
      ) : (
        <>
          <code className="project__folder" title={folder}>
            {folder}
          </code>
          <div className="project__folder-actions">
            <button type="button" className="secondary-button" disabled={working} onClick={choose}>
              Change folder&hellip;
            </button>
            <button type="button" className="secondary-button" disabled={running} onClick={check}>
              Check for changes
            </button>
            <button type="button" className="text-button" disabled={working} onClick={remove}>
              Remove folder
            </button>
          </div>
        </>
      )}

      {problem !== null && (
        <p className="settings-problem" role="alert">
          {problem}
        </p>
      )}

      {line !== null && (
        <p className="setting__help" role="status">
          {line}
        </p>
      )}

      {running && status !== null && (
        <progress
          className="project__progress"
          aria-label="Index progress"
          max={Math.max(1, reading ? status.filesTotal : status.chunks)}
          value={reading ? status.filesDone : status.vectors}
        />
      )}

      {status?.problem != null && (
        <p className="settings-problem" role="alert">
          {status.problem}
        </p>
      )}

      {indexedAt !== null && !running && (
        <p className="setting__help">Last checked {lastChecked(indexedAt)}</p>
      )}

      {folder !== null && model !== null && !model.installed && (
        <div className="project__search-model">
          {search.error !== null ? (
            <>
              <p className="settings-problem" role="alert">
                {search.error}
              </p>
              <button type="button" className="secondary-button" onClick={search.download}>
                Try again
              </button>
            </>
          ) : downloading ? (
            <>
              <p className="setting__help" role="status">
                Downloading the search model: {pct}%
              </p>
              <progress
                className="project__progress"
                aria-label="Search model download"
                max={total !== null && total > 0 ? total : 1}
                value={downloaded}
              />
              <button type="button" className="quiet-button" onClick={search.cancel}>
                Pause
              </button>
            </>
          ) : (
            <>
              <p className="setting__help">
                Meaning search also finds passages that say the same thing in other words. It needs
                a one-time download of {megabytes(model.sizeBytes)} from Hugging Face.
              </p>
              <button type="button" className="secondary-button" onClick={search.download}>
                Download search model
              </button>
            </>
          )}
        </div>
      )}
    </>
  );
}
