import { Icon } from "../icons";

export type NetState = "idle" | "network";

const LABEL: Record<NetState, string> = {
  idle: "On this computer only",
  network: "Using the internet",
};

/** Says whether anything is leaving this computer right now. */
export function StatusBar({ state }: { state: NetState }) {
  return (
    <p className="status-bar" role="status" aria-live="polite" data-state={state}>
      {state === "idle" ? (
        <Icon.Lock size={15} className="status-bar__icon" />
      ) : (
        <span className="status-bar__dot" aria-hidden="true" />
      )}
      <span>{LABEL[state]}</span>
    </p>
  );
}
