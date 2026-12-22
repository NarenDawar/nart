import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  commands,
  events,
  type AttachmentInfo,
  type ConversationId,
  type ProjectId,
} from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { Icon } from "../../icons";
import { AboutChip } from "./AboutChip";
import { Composer } from "./Composer";
import { InkMargin } from "./InkMargin";
import { MessageList, markPositions } from "./MessageList";
import { ModelPicker, usePageSetup, type ManageTarget } from "./ModelPicker";
import { useAttachments, type Chip } from "./useAttachments";
import { useChatStream } from "./useChatStream";
import { usePictureStatus } from "./usePictureStatus";
import { setRemoteReply } from "../remote/remoteActivity";
import { CanvasContext } from "../canvas/CanvasContext";
import { CanvasPanel } from "../canvas/CanvasPanel";
import { useCanvas } from "../canvas/useCanvas";
import "./chat.css";

interface ChatViewProps {
  /** `null`: a new, blank page. */
  conversationId: ConversationId | null;
  onCreated?: (id: ConversationId) => void;
  onChanged?: () => void;
  /** Opens Settings at its Models or Presets section. */
  onManage?: (where: ManageTarget) => void;
  /** The reader asked to print this page: print once it is ready. */
  printRequested?: boolean;
  /** Printing was handled (or the page could not be loaded to print). */
  onPrinted?: () => void;
  /** The heading to use for the printed page. */
  printTitle?: string;
  /** The project a page created by the first send goes in. */
  projectId?: ProjectId | null;
  /** The project this page belongs to, for the folder excerpts under a reply. */
  pageProjectId?: ProjectId | null;
  /** The project's name, said on the blank page. */
  projectName?: string;
}

const STARTERS = [
  {
    label: "Plan a slow weekend I can drive to",
    text: "Help me plan a slow weekend somewhere I can drive to in a few hours. I'd like quiet places, not crowds.",
  },
  {
    label: "Explain what a graphics card does here",
    text: "Explain in plain words what a graphics card does when a language model runs on my computer.",
  },
  {
    label: "Tighten a paragraph I wrote",
    text: "Make this paragraph shorter and clearer without changing what it says:\n\n",
  },
];

/** How close to the bottom still counts as "following" the reply. */
const STICK_PX = 96;

function BlankPage({
  onPick,
  projectName,
}: {
  onPick: (text: string) => void;
  projectName?: string;
}) {
  return (
    <section className="blank" aria-labelledby="blank-title">
      <h2 id="blank-title" className="blank__title">
        A blank page
      </h2>
      <p className="blank__body">
        Write anything below. The page is kept on this computer. The line on the left fills like ink
        as the model&rsquo;s memory of this page fills up.
      </p>
      {projectName !== undefined && (
        <p className="blank__project">
          <Icon.Folder size={14} /> New page in {projectName}
        </p>
      )}
      <ul className="blank__starters">
        {STARTERS.map((s) => (
          <li key={s.label}>
            <button
              type="button"
              className="starter"
              aria-label={`Start with: ${s.label}`}
              onClick={() => {
                onPick(s.text);
              }}
            >
              <span>{s.label}</span>
              <Icon.ChevronRight size={14} className="starter__icon" />
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

function Skeleton() {
  return (
    <div className="skeleton" aria-busy="true" aria-label="Opening the page">
      <div className="skeleton__bubble" />
      <div className="skeleton__line" />
      <div className="skeleton__line" />
      <div className="skeleton__line skeleton__line--short" />
      <div className="skeleton__bubble skeleton__bubble--short" />
      <div className="skeleton__line" />
      <div className="skeleton__line skeleton__line--short" />
    </div>
  );
}

/** Said near the message box on a page whose replies come from the remote engine. */
export const REMOTE_LABEL = "Replies come from your remote engine, not this computer";
/** The one-click way back after the remote engine dropped. */
export const SWITCH_TO_LOCAL = "Switch this page to a model on this computer";

// Not a React hook, whatever its name says: the app's command.
const switchPageToLocal = commands.useLocalForPage;

/** Said under the message box while the page's model is not available. */
export const READ_ONLY_REASON =
  "This page can't reply until it has a model that is on this computer. Choose one below.";

export function ChatView({
  conversationId,
  onCreated,
  onChanged,
  onManage,
  printRequested,
  onPrinted,
  printTitle,
  projectId,
  pageProjectId,
  projectName,
}: ChatViewProps) {
  /** The page id our own first send created; that change keeps the composer as is. */
  const createdHere = useRef<ConversationId | null>(null);
  const chat = useChatStream(conversationId, {
    projectId,
    onCreated: (id) => {
      createdHere.current = id;
      onCreated?.(id);
    },
    onChanged,
  });
  const setup = usePageSetup(conversationId);
  const canvas = useCanvas(conversationId);
  const {
    openWith: openCanvasWith,
    reopen: reopenCanvas,
    isOpen: canvasIsOpen,
    flush: flushCanvas,
  } = canvas;
  const [canvasSendError, setCanvasSendError] = useState<string | null>(null);
  const canvasActions = useMemo(
    () =>
      conversationId === null
        ? null
        : {
            openInCanvas: (title: string, lang: string | null, content: string) => {
              void openCanvasWith(title, lang, content);
            },
            reopen: () => {
              void reopenCanvas();
            },
          },
    [conversationId, openCanvasWith, reopenCanvas],
  );
  const [draft, setDraft] = useState("");
  const [chipText, setChipText] = useState<string | null>(null);
  const [think, setThink] = useState(false);
  const [web, setWeb] = useState(false);
  const [canUseWeb, setCanUseWeb] = useState(false);
  const [webProvider, setWebProvider] = useState("DuckDuckGo");
  const [switchError, setSwitchError] = useState<string | null>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const composerZone = useRef<HTMLDivElement>(null);
  const stick = useRef(true);

  const { thread, streaming, pending } = chat;
  const messages = thread?.messages ?? [];
  const memory = thread?.memory ?? null;
  const busy = pending || streaming !== null;
  const pageNotReady = conversationId !== null && (chat.loading || chat.loadError !== null);

  useEffect(() => {
    if (!printRequested || chat.loading) return;
    if (chat.loadError !== null) {
      onPrinted?.();
      return;
    }
    // Wait for this page's own thread (not the one shown before) and for any reply to finish.
    if (thread?.conversationId !== conversationId || streaming !== null) return;
    const before = document.title;
    const heading = printTitle !== undefined && printTitle !== "" ? printTitle : thread.title;
    if (heading !== "") document.title = heading;
    const restore = () => {
      document.title = before;
      window.removeEventListener("afterprint", restore);
    };
    window.addEventListener("afterprint", restore);
    onPrinted?.();
    requestAnimationFrame(() => {
      window.print();
    });
  }, [
    printRequested,
    chat.loading,
    chat.loadError,
    thread,
    streaming,
    conversationId,
    printTitle,
    onPrinted,
  ]);

  const files = useAttachments(
    conversationId,
    thread?.leafId ?? null,
    !busy && !pageNotReady && setup.model?.available !== false,
    composerZone,
  );
  const hasPicture = files.chips.some((c) => c.picture !== null);
  const modelKey = `${setup.model?.place ?? "none"}:${String(setup.model?.modelId ?? "")}:${setup.model?.name ?? ""}`;
  const pictureStatus = usePictureStatus(conversationId, modelKey, hasPicture);

  // The system-wide shortcut brought the window forward: the cursor belongs in the composer.
  useEffect(() => {
    const unlisten = events.summonShown.listen(() => {
      input.current?.focus();
    });
    return () => {
      void unlisten.then((stop) => {
        stop();
      });
    };
  }, []);

  // Another page: start at the bottom with an empty composer. A new page
  // starts with the cursor in the composer.
  const prevId = useRef(conversationId);
  useEffect(() => {
    const prev = prevId.current;
    prevId.current = conversationId;
    const own = prev === null && conversationId !== null && conversationId === createdHere.current;
    createdHere.current = null;
    if (own) return;
    stick.current = true;
    setDraft("");
    setChipText(null);
    setSwitchError(null);
    setCanvasSendError(null);
    setThink(false);
    setWeb(false);
    if (conversationId === null) input.current?.focus();
  }, [conversationId]);

  // A fact the model suggested saving for the last reply becomes the chip.
  const { aboutSuggestion, clearAboutSuggestion } = chat;
  useEffect(() => {
    if (aboutSuggestion === null) return;
    // The hook keeps the suggestion until a page shows it, then forgets it.
    // eslint-disable-next-line react-hooks/set-state-in-effect -- copy the hook's one-shot suggestion into the page's chip
    setChipText(aboutSuggestion);
    clearAboutSuggestion();
  }, [aboutSuggestion, clearAboutSuggestion]);

  // Follow the reply while the reader is at the bottom.
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  });

  const onScroll = () => {
    const el = scroller.current;
    if (!el) return;
    stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < STICK_PX;
  };

  const sendText = chat.send;
  const takeFiles = files.take;
  const restoreFiles = files.restore;
  const leafId = thread?.leafId ?? null;
  const send = useCallback(
    (text: string) => {
      stick.current = true;
      const chips = takeFiles();
      const useThink = think;
      const useWeb = web;
      // The Think and Web choices are for this message only.
      setThink(false);
      setWeb(false);
      setCanvasSendError(null);
      const putBack = () => {
        setDraft((d) => (d === "" ? text : d));
        restoreFiles(chips);
      };
      if (!canvasIsOpen || conversationId === null) {
        void sendText(text, chips, useThink, useWeb).then((ok) => {
          // Refused: give the words and the files back.
          if (!ok) putBack();
        });
        return;
      }
      void (async () => {
        await flushCanvas();
        let info: AttachmentInfo;
        try {
          info = await commands.attachCanvas(conversationId, leafId);
        } catch (e) {
          setCanvasSendError(errorText(e));
          putBack();
          return;
        }
        const used = chips.reduce((s, c) => s + c.tokens, 0) + info.tokens;
        if (used > info.limit) {
          void commands.dropAttachment(info.id).catch(() => undefined);
          setCanvasSendError(
            "The canvas is too big for this model's memory. Shorten it, or close the canvas to send without it.",
          );
          putBack();
          return;
        }
        const canvasChip: Chip = {
          id: info.id,
          filename: info.filename,
          tokens: info.tokens,
          byteSize: info.byteSize,
          picture: null,
          tooBig: null,
        };
        const ok = await sendText(text, [...chips, canvasChip], useThink, useWeb);
        if (!ok) {
          putBack();
          void commands.dropAttachment(info.id).catch(() => undefined);
        }
      })();
    },
    [
      sendText,
      takeFiles,
      restoreFiles,
      think,
      web,
      canvasIsOpen,
      flushCanvas,
      conversationId,
      leafId,
    ],
  );

  const pick = (text: string) => {
    setDraft(text);
    const el = input.current;
    if (el) {
      el.focus();
      requestAnimationFrame(() => {
        el.setSelectionRange(el.value.length, el.value.length);
      });
    }
  };

  const pageModel = setup.model;
  useEffect(() => {
    let cancelled = false;
    // Starting a new model: keep Web off until this page's model says it can use it.
    // eslint-disable-next-line react-hooks/set-state-in-effect -- reset before asking which model this page uses
    setCanUseWeb(false);
    commands.webAvailable(conversationId ?? null).then(
      (result) => {
        if (!cancelled) {
          setCanUseWeb(result.available);
          setWebProvider(result.provider);
        }
      },
      () => {
        // On error Web stays off.
      },
    );
    return () => {
      cancelled = true;
    };
  }, [conversationId, pageModel?.modelId, pageModel?.name]);
  const readOnly = pageModel !== null && !pageModel.available;
  const refreshPage = chat.refresh;
  const switched = useCallback(() => {
    setSwitchError(null);
    stick.current = true;
    refreshPage();
  }, [refreshPage]);
  const takeFallback = () => {
    const fb = pageModel?.fallback;
    if (!fb) return;
    setSwitchError(null);
    setup.switchModel({ kind: "local", modelId: fb.modelId }).then(switched, (e: unknown) => {
      setSwitchError(errorText(e));
    });
  };

  // Remote pages: say so near the composer, keep the status bar honest
  // while a reply is on its way, and learn after each reply whether the
  // engine answered.
  const remotePage = pageModel !== null && pageModel.place === "remote";
  const remoteDown = remotePage && pageModel.available && pageModel.reachable === false;
  const activityKey = useId();
  useEffect(() => {
    setRemoteReply(activityKey, remotePage && busy);
  }, [activityKey, remotePage, busy]);
  useEffect(
    () => () => {
      setRemoteReply(activityKey, false);
    },
    [activityKey],
  );
  const reloadModel = setup.reloadModel;
  const chatError = chat.error;
  useEffect(() => {
    if (remotePage && !busy) reloadModel();
  }, [remotePage, busy, chatError, reloadModel]);
  const [switching, setSwitching] = useState(false);
  const showModel = setup.showModel;
  const useThisComputer = () => {
    if (conversationId === null) return;
    const page = conversationId;
    setSwitchError(null);
    setSwitching(true);
    switchPageToLocal(page)
      .then(
        (m) => {
          showModel(page, m);
          switched();
        },
        (e: unknown) => {
          setSwitchError(errorText(e));
        },
      )
      .finally(() => {
        setSwitching(false);
      });
  };

  const fraction = memory && memory.capacity > 0 ? memory.used / memory.capacity : 0;
  const condensing =
    pending &&
    memory !== null &&
    (memory.state.kind === "needsCondense" || memory.state.kind === "warn");

  let body;
  if (chat.loading) body = <Skeleton />;
  else if (chat.loadError)
    body = (
      <div className="page-problem" role="alert">
        <p>This page could not be opened. {chat.loadError}</p>
        <button type="button" className="text-button text-button--primary" onClick={chat.reload}>
          Try again
        </button>
      </div>
    );
  else if (messages.length === 0) body = <BlankPage onPick={pick} projectName={projectName} />;
  else
    body = (
      <MessageList
        messages={messages}
        condensations={thread?.condensations ?? []}
        busy={busy}
        readOnly={readOnly}
        condensing={condensing}
        projectId={pageProjectId ?? null}
        onRegenerate={(id) => {
          stick.current = true;
          void chat.regenerate(id);
        }}
        onEdit={(id, text) => {
          stick.current = true;
          void chat.edit(id, text);
        }}
        onSwitch={(id) => {
          void chat.switchBranch(id);
        }}
        onRemember={(text) => {
          setChipText(text.trim().slice(0, 160));
        }}
      />
    );

  return (
    <CanvasContext.Provider value={canvasActions}>
      <div className={"chat-split" + (canvas.isOpen ? " chat-split--canvas" : "")}>
        <div className="chat">
          <div className="chat__body">
            <div className="chat__scroll" ref={scroller} onScroll={onScroll}>
              <div className="chat__page">
                <div className="chat__rail">
                  <InkMargin
                    fraction={fraction}
                    state={memory && memory.state.kind !== "ok" ? "warn" : "ok"}
                    marks={markPositions(messages, thread?.condensations ?? [])}
                  />
                </div>
                <div className="chat__content">{body}</div>
              </div>
            </div>
          </div>
          <div className="chat__foot">
            {chat.error && !(remoteDown && chat.error === pageModel.message) && (
              <div className="banner" data-kind="error" role="alert">
                <p>{chat.error}</p>
                <button
                  type="button"
                  className="icon-button icon-button--small"
                  aria-label="Dismiss"
                  title="Dismiss"
                  onClick={chat.dismissError}
                >
                  <Icon.X size={14} />
                </button>
              </div>
            )}
            {switchError && (
              <div className="banner" data-kind="error" role="alert">
                <p>{switchError}</p>
                <button
                  type="button"
                  className="icon-button icon-button--small"
                  aria-label="Dismiss"
                  title="Dismiss"
                  onClick={() => {
                    setSwitchError(null);
                  }}
                >
                  <Icon.X size={14} />
                </button>
              </div>
            )}
            {canvas.error && (
              <div className="banner" data-kind="error" role="alert">
                <p>{canvas.error}</p>
                <button
                  type="button"
                  className="icon-button icon-button--small"
                  aria-label="Dismiss"
                  title="Dismiss"
                  onClick={canvas.dismissError}
                >
                  <Icon.X size={14} />
                </button>
              </div>
            )}
            {canvasSendError && (
              <div className="banner" data-kind="error" role="alert">
                <p>{canvasSendError}</p>
                <button
                  type="button"
                  className="icon-button icon-button--small"
                  aria-label="Dismiss"
                  title="Dismiss"
                  onClick={() => {
                    setCanvasSendError(null);
                  }}
                >
                  <Icon.X size={14} />
                </button>
              </div>
            )}
            {readOnly && (
              <div className="page-model-note" role="status">
                <p>
                  {pageModel.message ?? `This page's model (${pageModel.name}) isn't available.`}
                </p>
                {pageModel.fallback ? (
                  <button
                    type="button"
                    className="secondary-button page-model-note__action"
                    disabled={busy}
                    onClick={takeFallback}
                  >
                    {pageModel.fallback.label}
                  </button>
                ) : (
                  onManage && (
                    <button
                      type="button"
                      className="secondary-button page-model-note__action"
                      onClick={() => {
                        onManage("models");
                      }}
                    >
                      Download a model
                    </button>
                  )
                )}
              </div>
            )}
            {remoteDown && (
              <div className="page-model-note" role="alert" data-kind="remote-down">
                {/* The reply itself carries the full reason; this note stays short. */}
                <p>Your remote engine isn't answering. Start it again, or use this computer.</p>
                <button
                  type="button"
                  className="secondary-button page-model-note__action"
                  disabled={busy || switching}
                  onClick={useThisComputer}
                >
                  {SWITCH_TO_LOCAL}
                </button>
              </div>
            )}
            {remotePage && pageModel.available && (
              <p className="remote-label" id="remote-label">
                <Icon.Globe size={14} className="remote-label__icon" />
                <span>{REMOTE_LABEL}</span>
              </p>
            )}
            {chat.notice && (
              <div className="banner" data-kind="warning" role="status">
                <p>{chat.notice}</p>
                <button
                  type="button"
                  className="icon-button icon-button--small"
                  aria-label="Dismiss"
                  title="Dismiss"
                  onClick={chat.dismissNotice}
                >
                  <Icon.X size={14} />
                </button>
              </div>
            )}
            {chipText !== null && (
              <AboutChip
                key={chipText}
                text={chipText}
                onDone={() => {
                  setChipText(null);
                }}
              />
            )}
            {canvas.isOpen && canvas.canvas && (
              <p className="canvas-note">
                Canvas “{canvas.canvas.title}” is sent with your next message.
              </p>
            )}
            <Composer
              value={draft}
              onChange={setDraft}
              onSend={send}
              onStop={chat.stop}
              streaming={streaming !== null}
              pending={pending}
              memory={memory}
              blocked={pageNotReady}
              readOnlyReason={readOnly ? READ_ONLY_REASON : null}
              footer={
                <ModelPicker
                  conversationId={conversationId}
                  setup={setup}
                  disabled={busy || pageNotReady}
                  onSwitched={switched}
                  onError={setSwitchError}
                  onManage={onManage}
                />
              }
              explainFull={chat.notice === null}
              inputRef={input}
              files={files.chips}
              filesBlocked={files.blocked}
              fileProblem={files.problem}
              reading={files.reading}
              willCondense={files.willCondense}
              dropping={files.dragging}
              onAttach={() => {
                void files.pick();
              }}
              onPastePictures={(pasted) => {
                void files.addPictures(pasted);
              }}
              onRemoveFile={files.remove}
              onDismissFileProblem={files.dismissProblem}
              pictures={{
                status: pictureStatus.status,
                progress: pictureStatus.progress,
                problem: pictureStatus.problem,
                onDownload: pictureStatus.download,
                onCancel: pictureStatus.cancel,
              }}
              zoneRef={composerZone}
              think={think}
              onThinkChange={setThink}
              canThink={pageModel === null ? true : pageModel.thinks}
              web={web}
              onWebChange={setWeb}
              canUseWeb={canUseWeb}
              webProvider={webProvider}
            />
          </div>
        </div>
        {canvas.isOpen && canvas.canvas && (
          <CanvasPanel
            canvas={canvas.canvas}
            text={canvas.text}
            onEdit={canvas.edit}
            onUndo={() => {
              void canvas.undo();
            }}
            onSaveAs={() => {
              void canvas.saveAs();
            }}
            onClose={() => {
              void canvas.close();
            }}
          />
        )}
      </div>
    </CanvasContext.Provider>
  );
}
