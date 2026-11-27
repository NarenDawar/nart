import { useState } from "react";
import { AppShell } from "./app/AppShell";
import { Sidebar } from "./app/Sidebar";
import { StatusBar } from "./app/StatusBar";
import { ChatView } from "./features/chat/ChatView";
import { ConversationList, useConversations } from "./features/conversations/ConversationList";
import type { ConversationId } from "./ipc/bindings";

export default function App() {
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
