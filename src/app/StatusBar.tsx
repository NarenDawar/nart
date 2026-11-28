import { Icon } from "../icons";
import { useNetActivity } from "./useNetActivity";

const IDLE = "On this computer only";
const BUSY = "Using the internet";

/**
 * Says whether anything is leaving this computer right now. It reads the
 * network door's live feed, so it is the same answer everywhere it appears.
 */
export function StatusBar() {
  const { active, detail } = useNetActivity();
  const busy = active > 0;
  return (
    <p
      className="status-bar"
      role="status"
      aria-live="polite"
      data-state={busy ? "network" : "idle"}
      title={busy && detail !== null ? detail : undefined}
    >
      {busy ? (
        <span className="status-bar__dot" aria-hidden="true" />
      ) : (
        <Icon.Lock size={15} className="status-bar__icon" />
      )}
      <span>{busy ? BUSY : IDLE}</span>
      {busy && detail !== null && <span className="visually-hidden">. {detail}</span>}
    </p>
  );
}
