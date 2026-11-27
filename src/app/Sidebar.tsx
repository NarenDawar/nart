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

export function Sidebar({ onNewPage, onOpenSettings, children }: SidebarProps) {
  return (
    <div className="sidebar">
      <p className="sidebar__wordmark">{APP_NAME}</p>
      <button type="button" className="sidebar__action" onClick={onNewPage}>
        <Icon.Plus />
        New page
      </button>
      <div className="sidebar__list">{children}</div>
      {onOpenSettings && (
        <button
          type="button"
          className="sidebar__action sidebar__action--quiet"
          onClick={onOpenSettings}
        >
          <Icon.Sliders />
          Settings
        </button>
      )}
    </div>
  );
}
