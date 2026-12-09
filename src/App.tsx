import { useCallback, useEffect, useState, type ReactNode } from "react";
import { AppShell } from "./app/AppShell";
import { EngineNote } from "./app/EngineNote";
import { Sidebar } from "./app/Sidebar";
import { StatusBar } from "./app/StatusBar";
import { APP_NAME } from "./brand";
import { setAppearance } from "./app/appearance";
import { ChatView } from "./features/chat/ChatView";
import { ConversationList, useConversations } from "./features/conversations/ConversationList";
import { FirstRun, SetupFrame } from "./features/first-run/FirstRun";
import { KeyMissingScreen } from "./features/first-run/KeyMissingScreen";
import { Settings } from "./features/settings/Settings";
import { UnlockScreen } from "./features/unlock/UnlockScreen";
import { commands, type AppStatus, type ConversationId } from "./ipc/bindings";
import { errorText } from "./ipc/errors";

/** The notebook itself: page list on the left, the page (or Settings) in the middle. */
function Notebook({ onDeleted }: { onDeleted: (notice: string | null) => void }) {
  const pages = useConversations();
  const [selected, setSelected] = useState<ConversationId | null>(null);
  const [inSettings, setInSettings] = useState(false);
  /** Where Settings opens when the page's picker sent the person there. */
  const [settingsFocus, setSettingsFocus] = useState<"models" | "presets" | null>(null);
  const refresh = pages.refresh;

  // The saved appearance, in case the remembered one is out of date.
  useEffect(() => {
    commands.getSettings().then(setAppearance, () => undefined);
  }, []);

  const title = inSettings
    ? "Settings"
    : selected === null
      ? "New page"
      : (pages.items.find((p) => p.id === selected)?.title ?? "");

  return (
    <AppShell
      sidebar={
        <Sidebar
          onNewPage={() => {
            setSelected(null);
            setInSettings(false);
          }}
          onOpenSettings={() => {
            setSettingsFocus(null);
            setInSettings(true);
          }}
        >
          <ConversationList
            items={pages.items}
            loading={pages.loading}
            error={pages.error}
            search={pages.search}
            onSearch={pages.setSearch}
            selectedId={inSettings ? null : selected}
            onSelect={(id) => {
              setSelected(id);
              setInSettings(false);
            }}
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
          <StatusBar />
        </>
      }
      main={
        inSettings ? (
          <Settings onDeleted={onDeleted} focus={settingsFocus} />
        ) : (
          <ChatView
            conversationId={selected}
            onCreated={(id) => {
              setSelected(id);
              void refresh();
            }}
            onChanged={() => void refresh()}
            onManage={(where) => {
              setSettingsFocus(where);
              setInSettings(true);
            }}
          />
        )
      }
    />
  );
}

/** Picks the screen for launch: recovery, first run, or the notebook. */
export default function App() {
  const [status, setStatus] = useState<AppStatus | null>(null);
  // Bumped after delete all data, so the notebook starts over with nothing
  // left of the old pages in memory.
  const [epoch, setEpoch] = useState(0);
  // What a delete could not finish, shown on whatever screen comes next.
  const [notice, setNotice] = useState<string | null>(null);

  const check = useCallback(() => {
    commands.appStatus().then(setStatus, (e: unknown) => {
      setStatus({ kind: "cannot_open", message: errorText(e) });
    });
  }, []);

  useEffect(check, [check]);

  const screen = ((): ReactNode => {
    if (status === null) return <div className="setup" aria-busy="true" />;
    switch (status.kind) {
      case "key_missing":
        return <KeyMissingScreen onReset={check} />;
      case "wrong_key":
        return <KeyMissingScreen reason="wrong_key" onReset={check} />;
      case "locked":
        return <UnlockScreen onUnlocked={check} />;
      case "needs_setup":
        return <FirstRun onDone={check} />;
      case "ready":
        return (
          <Notebook
            key={epoch}
            onDeleted={(n) => {
              setNotice(n);
              setEpoch((e) => e + 1);
              check();
            }}
          />
        );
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
  })();

  return (
    <>
      {notice !== null && (
        <div className="app-notice" role="status">
          <p>{notice}</p>
          <button
            type="button"
            className="quiet-button"
            onClick={() => {
              setNotice(null);
            }}
          >
            Dismiss
          </button>
        </div>
      )}
      {screen}
    </>
  );
}
