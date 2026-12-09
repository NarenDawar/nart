import type { ReactNode } from "react";
import { APP_NAME } from "../brand";
import { Icon } from "../icons";

interface SidebarProps {
  onNewPage: () => void;
  /** Shown in the footer only when settings exist to open. */
  onOpenSettings?: () => void;
  /** Shown in the footer, above Settings. */
  onOpenCompare?: () => void;
  /** Shown in the footer, above Compare, when an update is ready. */
  onOpenUpdate?: () => void;
  /** The footer entry whose view is open, marked for screen readers too. */
  current?: "compare" | "settings" | null;
  /** The conversation list. */
  children?: ReactNode;
}

/**
 * Wordmark, then the page navigation (new page and the list), then settings
 * outside the navigation landmark.
 */
export function Sidebar({
  onNewPage,
  onOpenSettings,
  onOpenCompare,
  onOpenUpdate,
  current = null,
  children,
}: SidebarProps) {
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
      {(onOpenSettings !== undefined ||
        onOpenCompare !== undefined ||
        onOpenUpdate !== undefined) && (
        <div className="sidebar__foot">
          {onOpenUpdate && (
            <button
              type="button"
              className="sidebar__action sidebar__action--quiet sidebar__action--update"
              onClick={onOpenUpdate}
            >
              Update ready
            </button>
          )}
          {onOpenCompare && (
            <button
              type="button"
              className="sidebar__action sidebar__action--quiet"
              aria-current={current === "compare" ? "page" : undefined}
              onClick={onOpenCompare}
            >
              <Icon.Columns />
              Compare
            </button>
          )}
          {onOpenSettings && (
            <button
              type="button"
              className="sidebar__action sidebar__action--quiet"
              aria-current={current === "settings" ? "page" : undefined}
              onClick={onOpenSettings}
            >
              <Icon.Sliders />
              Settings
            </button>
          )}
        </div>
      )}
    </div>
  );
}
