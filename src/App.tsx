import { useCallback, useEffect, useState, type ReactNode } from "react";
import { AppShell } from "./app/AppShell";
import { EngineNote } from "./app/EngineNote";
import { Sidebar } from "./app/Sidebar";
import { StatusBar } from "./app/StatusBar";
import { APP_NAME } from "./brand";
import { setAppearance } from "./app/appearance";
import { ChatView } from "./features/chat/ChatView";
import { Compare } from "./features/compare/Compare";
import { ConversationList, useConversations } from "./features/conversations/ConversationList";
import { FirstRun, SetupFrame } from "./features/first-run/FirstRun";
import { KeyMissingScreen } from "./features/first-run/KeyMissingScreen";
import { Settings } from "./features/settings/Settings";
import { useUpdate } from "./features/settings/useUpdate";
import { UnlockScreen } from "./features/unlock/UnlockScreen";
import { commands, type AppStatus, type ConversationId } from "./ipc/bindings";
import { errorText } from "./ipc/errors";
import "./app/print.css";

/** What the middle of the notebook shows. */
type View = "page" | "settings" | "compare";

/** The notebook itself: page list on the left, the page (or Settings, or Compare) in the middle. */
function Notebook({ onDeleted }: { onDeleted: (notice: string | null) => void }) {
  const pages = useConversations();
  const updater = useUpdate();
  const [selected, setSelected] = useState<ConversationId | null>(null);
  const [view, setView] = useState<View>("page");
  const [printId, setPrintId] = useState<ConversationId | null>(null);
  /** Where Settings opens when the page's picker sent the person there. */
  const [settingsFocus, setSettingsFocus] = useState<"models" | "presets" | "updates" | null>(null);
  const refresh = pages.refresh;

  // The saved appearance, in case the remembered one is out of date.
  useEffect(() => {
    commands.getSettings().then(setAppearance, () => undefined);
  }, []);

  const title =
    view === "settings"
      ? "Settings"
      : view === "compare"
        ? "Compare"
        : selected === null
          ? "New page"
          : (pages.items.find((p) => p.id === selected)?.title ?? "");

  const manage = (where: "models" | "presets") => {
    setSettingsFocus(where);
    setView("settings");
  };

  const startPrint = (id: ConversationId) => {
    setSelected(id);
    setView("page");
    setPrintId(id);
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "p") {
        e.preventDefault();
        if (view === "page" && selected !== null) startPrint(selected);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [view, selected]);

  const main = (() => {
    switch (view) {
      case "settings":
        return <Settings onDeleted={onDeleted} focus={settingsFocus} update={updater} />;
      case "compare":
        return (
          <Compare
            onOpenPage={(id) => {
              setSelected(id);
              setView("page");
              void refresh();
            }}
            onManage={manage}
          />
        );
      case "page":
        return (
          <ChatView
            conversationId={selected}
            onCreated={(id) => {
              setSelected(id);
              void refresh();
            }}
            onChanged={() => void refresh()}
            onManage={manage}
            printRequested={printId !== null && printId === selected}
            onPrinted={() => {
              setPrintId(null);
            }}
            printTitle={title}
          />
        );
    }
  })();

  return (
    <AppShell
      sidebar={
        <Sidebar
          current={view === "page" ? null : view}
          onNewPage={() => {
            setSelected(null);
            setView("page");
          }}
          onOpenCompare={() => {
            setView("compare");
          }}
          onOpenSettings={() => {
            setSettingsFocus(null);
            setView("settings");
          }}
          onOpenUpdate={
            updater.available !== null
              ? () => {
                  setSettingsFocus("updates");
                  setView("settings");
                }
              : undefined
          }
        >
          <ConversationList
            items={pages.items}
            loading={pages.loading}
            error={pages.error}
            search={pages.search}
            onSearch={pages.setSearch}
            selectedId={view === "page" ? selected : null}
            onSelect={(id) => {
              setSelected(id);
              setView("page");
            }}
            onPrint={startPrint}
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
      main={main}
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
