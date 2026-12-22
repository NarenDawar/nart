import { Fragment, useCallback, useEffect, useRef, useState } from "react";
import type { CondensationMark, MessageId, ProjectId } from "../../ipc/bindings";
import { CondensedMark } from "./CondensedMark";
import { Message } from "./Message";
import { Sources } from "./Sources";
import { SwitchMarker } from "./SwitchMarker";
import type { ChatMessage } from "./useChatStream";

interface MessageListProps {
  messages: ChatMessage[];
  condensations: CondensationMark[];
  busy: boolean;
  /** The page's model is not available: nothing new can be written here. */
  readOnly?: boolean;
  /** The reply that is waiting for its send may be condensing first. */
  condensing: boolean;
  /** The project this page belongs to, for opening folder excerpts. */
  projectId: ProjectId | null;
  onRegenerate: (id: MessageId) => void;
  onEdit: (id: MessageId, text: string) => void;
  onSwitch: (id: MessageId) => void;
  onRemember?: (text: string) => void;
}

/** How often new reply text is read out to screen readers. */
const ANNOUNCE_EVERY_MS = 2000;

/**
 * Reads a streaming reply to screen readers politely, a few sentences at a
 * time instead of every token.
 */
function useStreamAnnouncer(messages: ChatMessage[]): string {
  const last = messages.at(-1)?.message;
  const streamingId = last?.role === "assistant" && last.status === "streaming" ? last.id : null;
  const text = last?.role === "assistant" ? last.content : "";
  const lastId = last?.id ?? null;
  const [said, setSaid] = useState("");
  const spoken = useRef<{ id: MessageId | null; length: number }>({ id: null, length: 0 });
  const latest = useRef(text);

  const flush = useCallback(() => {
    const all = latest.current;
    const fresh = all.slice(spoken.current.length).trim();
    if (fresh !== "") {
      spoken.current.length = all.length;
      setSaid(fresh);
    }
  }, []);

  useEffect(() => {
    if (streamingId === null) return;
    spoken.current = { id: streamingId, length: 0 };
    const t = setInterval(flush, ANNOUNCE_EVERY_MS);
    return () => {
      clearInterval(t);
    };
  }, [streamingId, flush]);

  // The last words can arrive together with the end of the reply, so the rest
  // is read once the finished text is here.
  useEffect(() => {
    latest.current = text;
    if (streamingId === null && lastId !== null && spoken.current.id === lastId) flush();
  }, [text, streamingId, lastId, flush]);

  return said;
}

export function MessageList({
  messages,
  condensations,
  busy,
  readOnly = false,
  condensing,
  projectId,
  onRegenerate,
  onEdit,
  onSwitch,
  onRemember,
}: MessageListProps) {
  const announcement = useStreamAnnouncer(messages);
  const marksAfter = new Map(condensations.map((c) => [c.afterMessageId, c.summary]));
  // The last message that is not a switch line keeps its tools in view.
  let lastShown = -1;
  messages.forEach((m, i) => {
    if (m.marker === null && m.message.role !== "system") lastShown = i;
  });
  return (
    <>
      <ol className="messages" aria-label="Messages">
        {messages.map((item, i) => {
          const summary = marksAfter.get(item.message.id);
          const last = i === messages.length - 1;
          const parent =
            item.message.role === "assistant" && item.message.parentId !== null
              ? messages.find((m) => m.message.id === item.message.parentId)
              : undefined;
          const showSources =
            parent !== undefined &&
            parent.sources.length > 0 &&
            item.message.status !== "streaming";
          // A switch of model or preset: a quiet line, never a reply.
          const row =
            item.marker !== null ? (
              <li className="messages__item messages__item--switch">
                <SwitchMarker marker={item.marker} />
              </li>
            ) : item.message.role === "system" ? null : (
              <li className="messages__item" data-last={i === lastShown}>
                <Message
                  item={item}
                  busy={busy}
                  readOnly={readOnly}
                  canvas={item.canvas}
                  condensing={i === lastShown && condensing}
                  onRegenerate={onRegenerate}
                  onEdit={onEdit}
                  onSwitch={onSwitch}
                  onRemember={onRemember}
                />
                {showSources && <Sources sources={parent.sources} projectId={projectId} />}
              </li>
            );
          return (
            <Fragment key={item.message.id}>
              {row}
              {summary !== undefined && !last && (
                <li className="messages__item messages__item--mark">
                  <CondensedMark summary={summary} />
                </li>
              )}
            </Fragment>
          );
        })}
      </ol>
      <div className="visually-hidden" aria-live="polite" aria-atomic="true">
        {announcement}
      </div>
    </>
  );
}

/** Where each condensation sits along the conversation, 0 (top) to 1 (bottom). */
export function markPositions(
  messages: ChatMessage[],
  condensations: CondensationMark[],
): number[] {
  if (messages.length === 0) return [];
  return condensations.flatMap((c) => {
    const i = messages.findIndex((m) => m.message.id === c.afterMessageId);
    return i < 0 ? [] : [(i + 1) / messages.length];
  });
}
