import type { ReactNode } from "react";
import { APP_NAME } from "../brand";
import { Icon } from "../icons";

interface SidebarProps {
  onNewPage: () => void;
  /** Shown in the footer only when settings exist to open. */
  onOpenSettings?: () => void;
  /** The conversation list. */
  children?: ReactNode;
}

/**
 * Wordmark, then the page navigation (new page and the list), then settings
 * outside the navigation landmark.
 */
export function Sidebar({ onNewPage, onOpenSettings, children }: SidebarProps) {
  return (
    <div className="sidebar">
      <div className="sidebar__wordmark" translate="no">
        {APP_NAME}
      </div>
      <nav className="sidebar__nav" aria-label="Pages">
        <button type="button" className="sidebar__action" onClick={onNewPage}>
          <Icon.Plus />
          New page
        </button>
        <div className="sidebar__list">{children}</div>
      </nav>
      {onOpenSettings && (
        <div className="sidebar__foot">
          <button
            type="button"
            className="sidebar__action sidebar__action--quiet"
            onClick={onOpenSettings}
          >
            <Icon.Sliders />
            Settings
          </button>
        </div>
      )}
    </div>
  );
}
