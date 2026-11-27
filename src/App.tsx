import { AppShell } from "./app/AppShell";
import { Sidebar } from "./app/Sidebar";
import { StatusBar } from "./app/StatusBar";

// Placeholder composition. The chat view (Task 10) fills `main` and the list.
export default function App() {
  return (
    <AppShell
      sidebar={
        <Sidebar onNewPage={() => undefined}>
          <p className="shell-empty__hint">Your pages will show up here.</p>
        </Sidebar>
      }
      bar={<StatusBar state="idle" />}
      main={
        <section className="shell-empty">
          <h1 className="shell-empty__title">A blank page</h1>
          <p className="shell-empty__body">
            Start a new page to talk with a model. Everything you write stays on this computer.
          </p>
        </section>
      }
    />
  );
}
