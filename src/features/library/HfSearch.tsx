import { useEffect, useId, useRef, useState } from "react";
import { commands, type HfFile, type HfFiles, type HfRepo } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { Icon } from "../../icons";
import { formatBytes } from "../first-run/format";
import { DownloadProgress, TooBigConfirm } from "./DownloadParts";
import { FitLine } from "./FitBadge";
import type { useDownload } from "./useDownload";

/** Shown when a repo does not say what its license allows and the app sent no note. */
export const UNKNOWN_LICENSE =
  "This model does not say what its license allows. Read its page on Hugging Face before you use it for anything beyond trying it out.";

type Download = ReturnType<typeof useDownload>;

function count(n: number, one: string, many: string): string {
  return `${n.toLocaleString()} ${n === 1 ? one : many}`;
}

function LicenseLine({ license, note }: { license: string | null; note: string | null }) {
  const warning = note ?? (license === null ? UNKNOWN_LICENSE : null);
  return (
    <>
      <span>{license === null ? "License not stated" : `License: ${license}`}</span>
      {warning !== null && <span className="lib-warning">{warning}</span>}
    </>
  );
}

function FileRow({
  repo,
  revision,
  file,
  download,
}: {
  repo: string;
  revision: string;
  file: HfFile;
  download: Download;
}) {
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
  const modelId = `hf:${repo}/${file.file}`;
  const mine = download.state?.modelId === modelId ? download.state : null;

  const start = () => {
    setConfirming(false);
    void download.begin({
      modelId,
      name: file.file,
      sizeBytes: file.size,
      run: () => commands.hfDownload(repo, file.file, revision),
    });
  };

  return (
    <li className="lib-row lib-row--file">
      <div className="lib-row__main">
        <p className="lib-row__name lib-row__name--file">{file.file}</p>
        <p className="lib-row__meta">
          <span>{formatBytes(file.size)}</span>
          {file.quant !== null && <span>{file.quant}</span>}
          <FitLine fit={file.badge} label={file.badgeLabel} tokensPerSec={file.estTokensPerSec} />
        </p>
      </div>
      <div className="lib-row__action">
        <button
          ref={downloadButton}
          type="button"
          className="secondary-button lib-button"
          aria-label={`Download ${file.file}`}
          disabled={download.busy || confirming || mine !== null}
          onClick={() => {
            if (file.badge === "too_big") setConfirming(true);
            else start();
          }}
        >
          Download
        </button>
      </div>
      {confirming && (
        <div className="lib-row__wide">
          <TooBigConfirm
            name={file.file}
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

function RepoRow({ repo, download }: { repo: HfRepo; download: Download }) {
  const [open, setOpen] = useState(false);
  const [files, setFiles] = useState<HfFiles | null>(null);
  const [loading, setLoading] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const panelId = useId();

  const toggle = async () => {
    if (open) {
      setOpen(false);
      return;
    }
    setOpen(true);
    if (files !== null) return;
    setLoading(true);
    setProblem(null);
    try {
      setFiles(await commands.hfFiles(repo.repo));
    } catch (e) {
      setProblem(errorText(e));
    } finally {
      setLoading(false);
    }
  };

  return (
    <li className="lib-row lib-row--repo">
      <div className="lib-row__main">
        <p className="lib-row__name">{repo.repo}</p>
        <p className="lib-row__meta">
          <span>{count(repo.downloads, "download", "downloads")}</span>
          <span>{count(repo.likes, "like", "likes")}</span>
          <span>{repo.license === null ? "License not stated" : `License: ${repo.license}`}</span>
        </p>
      </div>
      <div className="lib-row__action">
        <button
          type="button"
          className="text-button text-button--primary lib-toggle"
          aria-expanded={open}
          aria-controls={panelId}
          aria-label={`${open ? "Hide" : "Show"} files in ${repo.repo}`}
          onClick={() => void toggle()}
        >
          {open ? "Hide files" : "Show files"}
          <Icon.Chevron size={14} className="lib-toggle__icon" />
        </button>
      </div>
      {open && (
        <div className="lib-row__wide lib-files" id={panelId}>
          {loading && (
            <p className="lib-quiet" aria-busy="true">
              Reading the list of files
            </p>
          )}
          {problem !== null && (
            <p className="lib-problem" role="alert">
              {problem}
            </p>
          )}
          {files !== null && (
            <>
              <p className="lib-files__license">
                <LicenseLine license={files.license} note={files.licenseNote} />
              </p>
              {files.files.length === 0 ? (
                <p className="lib-quiet">
                  There is no single-file model here that this app can use.
                </p>
              ) : (
                <ul className="lib-list lib-list--files" aria-label={`Files in ${repo.repo}`}>
                  {files.files.map((f) => (
                    <FileRow
                      key={f.file}
                      repo={files.repo}
                      revision={files.revision}
                      file={f}
                      download={download}
                    />
                  ))}
                </ul>
              )}
              {files.notes.map((n) => (
                <p key={n} className="lib-quiet">
                  {n}
                </p>
              ))}
            </>
          )}
        </div>
      )}
    </li>
  );
}

/**
 * Hugging Face search for people who want a model the list does not have.
 * Nothing is sent until the person has read that it goes online and chose
 * to continue.
 */
export function HfSearch({ download }: { download: Download }) {
  const [accepted, setAccepted] = useState(false);
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<HfRepo[] | null>(null);
  const [searching, setSearching] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const inputId = useId();

  const search = async () => {
    const q = query.trim();
    if (q === "") {
      setProblem("Type a model name or a word to search for.");
      return;
    }
    setSearching(true);
    setProblem(null);
    try {
      setResults(await commands.hfSearch(q));
    } catch (err) {
      setProblem(errorText(err));
    } finally {
      setSearching(false);
    }
  };

  return (
    <div className="settings-sub">
      <h3 className="settings-sub__title">Search Hugging Face</h3>
      <p className="settings-sub__lead">
        For a model that is not in the list above. Searching goes online to huggingface.co, and each
        search is recorded in the network log. Models found there are not checked by this app, so
        read a model&rsquo;s license before you download it.
      </p>
      {!accepted ? (
        <div className="settings-actions">
          <button
            type="button"
            className="secondary-button"
            onClick={() => {
              setAccepted(true);
            }}
          >
            Continue to search
          </button>
        </div>
      ) : (
        <>
          <form
            className="lib-search"
            role="search"
            onSubmit={(e) => {
              e.preventDefault();
              void search();
            }}
          >
            <label className="visually-hidden" htmlFor={inputId}>
              Search Hugging Face
            </label>
            <Icon.Search size={15} className="lib-search__icon" />
            <input
              id={inputId}
              className="lib-search__input"
              type="search"
              placeholder="A model name, like qwen or llama"
              autoComplete="off"
              spellCheck={false}
              maxLength={100}
              autoFocus
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
              }}
            />
            <button type="submit" className="secondary-button" disabled={searching}>
              {searching ? "Searching" : "Search"}
            </button>
          </form>
          {problem !== null && (
            <p className="lib-problem" role="alert">
              {problem}
            </p>
          )}
          {results !== null && results.length === 0 && (
            <p className="lib-quiet lib-quiet--spaced">
              No GGUF models matched. Try a shorter name, or the name of the model family.
            </p>
          )}
          {results !== null && results.length > 0 && (
            <ul className="lib-list" aria-label="Hugging Face results">
              {results.map((r) => (
                <RepoRow key={r.repo} repo={r} download={download} />
              ))}
            </ul>
          )}
        </>
      )}
    </div>
  );
}
