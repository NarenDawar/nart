import { Icon } from "../icons";
import { useRemoteReplyInFlight } from "../features/remote/remoteActivity";
import { useNetActivity } from "./useNetActivity";

const IDLE = "On this computer only";
const BUSY = "Using the internet";
const REMOTE = "Using your remote engine";

/**
 * Says whether anything is leaving this computer right now. It reads the
 * network door's live feed, so it is the same answer everywhere it appears,
 * and a remote reply being written counts the whole time it is on its way.
 */
export function StatusBar() {
  const { active, detail } = useNetActivity();
  const remote = useRemoteReplyInFlight();
  const busy = active > 0 || remote;
  const label = remote ? REMOTE : BUSY;
  const shownDetail = active > 0 ? detail : null;
  return (
    <p
      className="status-bar"
      role="status"
      aria-live="polite"
      data-state={busy ? "network" : "idle"}
      title={busy && shownDetail !== null ? shownDetail : undefined}
    >
      {busy ? (
        <span className="status-bar__dot" aria-hidden="true" />
      ) : (
        <Icon.Lock size={15} className="status-bar__icon" />
      )}
      <span>{busy ? label : IDLE}</span>
      {busy && shownDetail !== null && <span className="visually-hidden">. {shownDetail}</span>}
    </p>
  );
}
