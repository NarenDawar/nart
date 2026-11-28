import { useCallback, useEffect, useState } from "react";
import { AppShell } from "./app/AppShell";
import { EngineNote } from "./app/EngineNote";
import { Sidebar } from "./app/Sidebar";
import { StatusBar } from "./app/StatusBar";
import { APP_NAME } from "./brand";
import { ChatView } from "./features/chat/ChatView";
import { ConversationList, useConversations } from "./features/conversations/ConversationList";
import { FirstRun, SetupFrame } from "./features/first-run/FirstRun";
import { KeyMissingScreen } from "./features/first-run/KeyMissingScreen";
import { commands, type AppStatus, type ConversationId } from "./ipc/bindings";
import { errorText } from "./ipc/errors";

/** The notebook itself: page list on the left, the page in the middle. */
function Notebook() {
  const pages = useConversations();
  const [selected, setSelected] = useState<ConversationId | null>(null);
  const refresh = pages.refresh;

  const title =
    selected === null ? "New page" : (pages.items.find((p) => p.id === selected)?.title ?? "");

  return (
    <AppShell
      sidebar={
        <Sidebar
          onNewPage={() => {
            setSelected(null);
          }}
        >
          <ConversationList
            items={pages.items}
            loading={pages.loading}
            error={pages.error}
            search={pages.search}
            onSearch={pages.setSearch}
            selectedId={selected}
            onSelect={setSelected}
            onRename={pages.rename}
            onDelete={async (id) => {
              await pages.remove(id);
              if (id === selected) setSelected(null);
            }}
          />
        </Sidebar>
      }
      bar={
        <>
          <h1 className="page-title" title={title}>
            {title}
          </h1>
          <EngineNote />
          <StatusBar state="idle" />
        </>
      }
      main={
        <ChatView
          conversationId={selected}
          onCreated={(id) => {
            setSelected(id);
            void refresh();
          }}
          onChanged={() => void refresh()}
        />
      }
    />
  );
}

/** Picks the screen for launch: recovery, first run, or the notebook. */
export default function App() {
  const [status, setStatus] = useState<AppStatus | null>(null);

  const check = useCallback(() => {
    commands.appStatus().then(setStatus, (e: unknown) => {
      setStatus({ kind: "cannot_open", message: errorText(e) });
    });
  }, []);

  useEffect(check, [check]);

  if (status === null) return <div className="setup" aria-busy="true" />;
  switch (status.kind) {
    case "key_missing":
      return <KeyMissingScreen onReset={check} />;
    case "needs_setup":
      return <FirstRun onDone={check} />;
    case "ready":
      return <Notebook />;
    case "cannot_open":
      return (
        <SetupFrame>
          <section className="setup-step" aria-labelledby="open-title">
            <h1 id="open-title" className="setup-step__title">
              {APP_NAME} could not open your notebook
            </h1>
            <p className="setup-step__lead">
              {status.message ??
                "Your notebook could not be opened just now. Try again in a moment."}
            </p>
            <div className="setup-step__actions">
              <button type="button" className="primary-button" onClick={check}>
                Try again
              </button>
            </div>
          </section>
        </SetupFrame>
      );
  }
}
