import type { ReactElement } from "react";
import { APP_NAME } from "../../brand";
import { Switch } from "./Switch";
import type { UpdateState } from "./useUpdate";

/** The update the last check found: what is new, and the way to install it. */
function UpdateCard({ update }: { update: UpdateState }): ReactElement | null {
  const available = update.available;
  if (available === null) return null;

  const notes = available.notes;
  const shownNotes = notes.length > 600 ? `${notes.slice(0, 600)}...` : notes;

  const total = update.progress?.total ?? null;
  const downloaded = update.progress?.downloaded ?? 0;
  const percent =
    total !== null && total > 0
      ? Math.min(100, Math.max(0, Math.floor((downloaded / total) * 100)))
      : 0;
  const megabytes = (bytes: number) => Math.round(bytes / 1_000_000);

  return (
    <div className="update-card">
      <h3 className="settings-sub__title">
        {APP_NAME} {available.version} is ready to install
      </h3>
      {notes !== "" && <p className="update-card__notes">{shownNotes}</p>}
      {update.installing ? (
        <>
          <div
            className="download__track"
            role="progressbar"
            aria-label="Downloading the update"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={percent}
          >
            <div className="download__fill" style={{ width: `${String(percent)}%` }} />
          </div>
          <p className="settings-note" role="status">
            {update.progress !== null && total !== null
              ? `Downloading the update, ${String(megabytes(downloaded))} of ${String(megabytes(total))} MB`
              : "Downloading the update..."}
          </p>
        </>
      ) : (
        <button
          type="button"
          className="primary-button"
          onClick={() => {
            update.install();
          }}
        >
          Install and restart
        </button>
      )}
    </div>
  );
}

/** The Updates section: the automatic-check switch, a check now, and the card. */
export function Updates(props: {
  update: UpdateState;
  autoCheck: boolean;
  onAutoCheck: (on: boolean) => void;
}): ReactElement {
  const { update, autoCheck, onAutoCheck } = props;
  const { available, checking, result, error, installing } = update;

  return (
    <section className="settings-section" aria-labelledby="set-updates">
      <h2 className="settings-section__title" id="set-updates" tabIndex={-1}>
        Updates
      </h2>
      <Switch
        label="Check for updates automatically"
        help={`${APP_NAME} only goes online for this when the switch is on, or when you press Check now. Each check shows in the network log.`}
        checked={autoCheck}
        onChange={onAutoCheck}
      />
      <div className="settings-actions">
        <button
          type="button"
          className="secondary-button"
          disabled={checking || installing}
          onClick={() => {
            update.check();
          }}
        >
          {checking ? "Checking..." : "Check now"}
        </button>
      </div>
      {result === "none" && !available && (
        <p className="settings-note" role="status">
          You have the newest version.
        </p>
      )}
      {error !== null && (
        <p className="settings-note" role="alert">
          {error}
        </p>
      )}
      {available && <UpdateCard update={update} />}
    </section>
  );
}
