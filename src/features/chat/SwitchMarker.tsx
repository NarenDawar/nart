import type { SwitchMarker as SwitchMarkerData } from "../../ipc/bindings";

/**
 * The words for a switch in the page. They follow the Markdown export
 * ("Switched to X on this computer.", "Preset changed to X."), shortened for
 * a line that sits in the page itself.
 */
export function switchMarkerText(m: SwitchMarkerData): string {
  if (m.switch === "preset") return `Preset changed to ${m.to}`;
  if (m.where === "remote") return `Switched to remote engine: ${m.to}`;
  return `Switched to ${m.to}`;
}

/** A quiet centred line where the page's model or preset changed. */
export function SwitchMarker({ marker }: { marker: SwitchMarkerData }) {
  return (
    <p className="switch-mark">
      <span className="switch-mark__text">{switchMarkerText(marker)}</span>
    </p>
  );
}
