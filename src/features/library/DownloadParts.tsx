import { useEffect, useId, useRef } from "react";
import { formatBytes, formatSpeed, formatTimeLeft } from "../first-run/format";
import type { DownloadState } from "./useDownload";

/** A thin line that fills, with the figures under it, and pause or resume. */
export function DownloadProgress({
  state,
  onPause,
  onResume,
  onDiscard,
}: {
  state: DownloadState;
  onPause: () => void;
  onResume: () => void;
  onDiscard: () => void;
}) {
  const { downloaded, total, bytesPerSec, phase } = state;
  const percent = total > 0 ? Math.min(100, Math.floor((downloaded / total) * 100)) : 0;
  const checking = phase === "running" && total > 0 && downloaded >= total;
  const timeLeft = formatTimeLeft(Math.max(0, total - downloaded), bytesPerSec);

  return (
    <div className="lib-download download" data-phase={phase}>
      <div
        className="download__track"
        role="progressbar"
        aria-label={`Downloading ${state.name}`}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent}
      >
        <div className="download__fill" style={{ width: `${String(percent)}%` }} />
      </div>
      <div className="lib-download__row">
        <p className="download__figures">
          <span className="download__amount">
            {`${formatBytes(downloaded)} of ${formatBytes(total)}`}
          </span>
          {phase === "running" && !checking && bytesPerSec > 0 && (
            <>
              <span>{formatSpeed(bytesPerSec)}</span>
              {timeLeft !== null && <span>{timeLeft}</span>}
            </>
          )}
          {phase === "running" && !checking && bytesPerSec <= 0 && <span>Connecting</span>}
          {checking && <span>Checking the file</span>}
          {phase === "pausing" && <span>Pausing</span>}
          {phase === "paused" && <span>Paused. Resume to pick up where it stopped.</span>}
        </p>
        <div className="lib-download__actions">
          {(phase === "running" || phase === "pausing") && (
            <button
              type="button"
              className="text-button"
              disabled={phase === "pausing" || checking}
              onClick={onPause}
            >
              Pause
            </button>
          )}
          {(phase === "paused" || phase === "error") && state.own && (
            <button type="button" className="text-button text-button--primary" onClick={onResume}>
              {phase === "paused" ? "Resume" : "Try again"}
            </button>
          )}
          {(phase === "paused" || phase === "error") && (
            <button type="button" className="text-button" onClick={onDiscard}>
              Discard
            </button>
          )}
        </div>
      </div>
      {phase === "error" && state.message !== null && (
        <p className="lib-problem" role="alert">
          {state.message}
        </p>
      )}
    </div>
  );
}

/**
 * Asked before a download that is too big for this PC. Inline, under the
 * model, so the list stays in view.
 */
export function TooBigConfirm({
  name,
  onConfirm,
  onCancel,
}: {
  name: string;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const titleId = useId();
  const bodyId = useId();
  const cancel = useRef<HTMLButtonElement>(null);
  // The Download button is disabled while this shows, so focus moves here;
  // entering the group reads its title and warning.
  useEffect(() => {
    cancel.current?.focus();
  }, []);
  return (
    <div className="lib-confirm" role="group" aria-labelledby={titleId} aria-describedby={bodyId}>
      <p className="lib-confirm__title" id={titleId}>
        {name} is too big for this PC
      </p>
      <p className="lib-confirm__body" id={bodyId}>
        It needs more memory than this computer has. It may not load at all, or it may make the
        whole computer slow while it writes. Download it only if you want to try anyway.
      </p>
      <div className="lib-confirm__actions">
        <button ref={cancel} type="button" className="secondary-button" onClick={onCancel}>
          Cancel
        </button>
        <button type="button" className="danger-button" onClick={onConfirm}>
          Download anyway
        </button>
      </div>
    </div>
  );
}
