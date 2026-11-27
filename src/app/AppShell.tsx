import type { ReactNode } from "react";
import "./shell.css";

interface AppShellProps {
  /** Left column: the conversation list (usually `<Sidebar>`). */
  sidebar: ReactNode;
  /** Top row of the main column: model picker on the left, `<StatusBar>` on the right. */
  bar?: ReactNode;
  /** The page itself: the chat view, settings, or an empty state. */
  main: ReactNode;
}

export function AppShell({ sidebar, bar, main }: AppShellProps) {
  return (
    <div className="shell">
      <nav className="shell__sidebar" aria-label="Pages">
        {sidebar}
      </nav>
      <div className="shell__column">
        {bar !== undefined && <header className="shell__bar">{bar}</header>}
        <main className="shell__main">{main}</main>
      </div>
    </div>
  );
}
