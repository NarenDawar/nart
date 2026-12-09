import { useCallback, useEffect, useRef, useState } from "react";
import {
  commands,
  type CompareId,
  type CompareSummary,
  type ConversationId,
  type InstalledView,
  type Side,
  type Verdict,
} from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { Icon } from "../../icons";
import { AnswerPane } from "./AnswerPane";
import { CompareStart } from "./CompareStart";
import { History } from "./History";
import { MSG_NOT_FINISHED, compareStore, useCompare, useCompareSnapshot } from "./useCompare";
import { VoteBar } from "./VoteBar";
import "../chat/chat.css";
import "../conversations/conversations.css";
import "../first-run/firstRun.css";
import "../settings/settings.css";
import "./compare.css";

interface CompareProps {
  /** A comparison to open at once (otherwise the start form shows). */
  sessionId?: CompareId;
  /** Keep chatting made page `id`: show it. */
  onOpenPage: (id: ConversationId) => void;
  /** Open Settings at Models. */
  onManage: (where: "models") => void;
}

/** The sides in the order their Keep chatting buttons show: the winner first. */
function keepOrder(verdict: Verdict): Side[] {
  return verdict === "b" ? ["b", "a"] : ["a", "b"];
}

function Session({
  id,
  pendingPrompt,
  focusOnOpen,
  onBack,
  onOpenPage,
}: {
  id: CompareId | null;
  /** The question just sent, shown until the saved one is read. */
  pendingPrompt: string | null;
  focusOnOpen: boolean;
  onBack: () => void;
  onOpenPage: (id: ConversationId) => void;
}) {
  const c = useCompare(id);
  const { a, b } = c.answers;
  const reveal = c.view?.reveal ?? null;
  const [retrying, setRetrying] = useState(false);
  const [keeping, setKeeping] = useState(false);
  const top = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (focusOnOpen) top.current?.focus();
  }, [focusOnOpen]);

  if (retrying && !c.running && c.view !== null && !c.busy) {
    // The retry settled (or was refused): the button comes back.
    setRetrying(false);
  }

  const shared =
    a.state === "failed" &&
    b.state === "failed" &&
    a.reason !== null &&
    a.reason === b.reason &&
    a.reason !== MSG_NOT_FINISHED
      ? a.reason
      : null;
  const unfinished = a.state !== "done" || b.state !== "done";
  const showRetry = reveal === null && c.view !== null && ((unfinished && !c.running) || retrying);
  const { vote } = c;
  const onVote = useCallback(
    (v: Verdict) => {
      void vote(v);
    },
    [vote],
  );

  const keep = async (side: Side) => {
    if (keeping) return;
    setKeeping(true);
    const page = await c.keepChatting(side);
    if (page === null) setKeeping(false);
    else onOpenPage(page);
  };

  return (
    <div className="compare-session" ref={top} tabIndex={-1} aria-label="Comparison">
      <div className="compare-session__top">
        <button type="button" className="text-button compare-back" onClick={onBack}>
          <Icon.ChevronLeft size={15} />
          All comparisons
        </button>
      </div>

      <div className="compare-question">
        <h2 className="compare-question__label">Question</h2>
        <p className="compare-question__text">{c.view?.prompt ?? pendingPrompt ?? ""}</p>
      </div>

      {shared !== null && (
        <p className="compare-problem compare-problem--block" role="alert">
          {shared}
        </p>
      )}

      <div className="answers">
        <AnswerPane
          side="a"
          answer={a}
          name={reveal?.nameA ?? null}
          sharedReason={shared !== null}
        />
        <AnswerPane
          side="b"
          answer={b}
          name={reveal?.nameB ?? null}
          sharedReason={shared !== null}
        />
      </div>

      {(c.running || showRetry || id === null) && (
        <div className="compare-actions">
          {(c.running || id === null) && (
            <button
              type="button"
              className="secondary-button compare-actions__button"
              disabled={id === null}
              onClick={() => void c.stop()}
            >
              <Icon.Stop size={13} />
              Stop
            </button>
          )}
          {showRetry && (
            <button
              type="button"
              className="secondary-button compare-actions__button"
              disabled={c.busy || retrying}
              onClick={() => {
                setRetrying(true);
                void c.retry();
              }}
            >
              <Icon.Refresh size={14} />
              Try again
            </button>
          )}
          {showRetry && !c.running && c.busy && (
            <p className="compare-actions__note">Another comparison is running.</p>
          )}
        </div>
      )}

      {c.problem !== null && (
        <p className="compare-problem" role="alert">
          {c.problem}
        </p>
      )}

      <VoteBar
        canVote={c.canVote}
        chosen={reveal?.verdict ?? null}
        busy={c.voting}
        onVote={onVote}
      />

      {reveal !== null && (
        <div className="compare-after">
          {keepOrder(reveal.verdict).map((side) => {
            const name = side === "a" ? reveal.nameA : reveal.nameB;
            return (
              <button
                key={side}
                type="button"
                className={
                  side === keepOrder(reveal.verdict)[0] ? "primary-button" : "secondary-button"
                }
                disabled={keeping}
                onClick={() => void keep(side)}
              >
                Keep chatting with {name}
              </button>
            );
          })}
          <button type="button" className="quiet-button" onClick={onBack}>
            New comparison
          </button>
        </div>
      )}
    </div>
  );
}

/** Models that can answer: installed, with their file in place. */
function usable(models: InstalledView[]): InstalledView[] {
  return models.filter((m) => m.filePresent);
}

/**
 * Compare: the start form and earlier comparisons, or one comparison with
 * its two answers, the vote and, after it, the names.
 */
export function Compare({ sessionId, onOpenPage, onManage }: CompareProps) {
  const snap = useCompareSnapshot();
  const [models, setModels] = useState<InstalledView[] | null>(null);
  const [modelsError, setModelsError] = useState<string | null>(null);
  const [first, setFirst] = useState<number | null>(null);
  const [second, setSecond] = useState<number | null>(null);
  const [prompt, setPrompt] = useState("");
  const [startProblem, setStartProblem] = useState<string | null>(null);
  const [openId, setOpenId] = useState<CompareId | null>(sessionId ?? null);
  const [pendingPrompt, setPendingPrompt] = useState<string | null>(null);
  const [justStarted, setJustStarted] = useState(false);
  const [history, setHistory] = useState<CompareSummary[] | null>(null);
  const [historyError, setHistoryError] = useState<string | null>(null);

  const loadModels = useCallback(() => {
    commands.libraryView().then(
      (v) => {
        const list = usable(v.installed);
        setModels(list);
        setModelsError(null);
        const one = list.find((m) => m.isDefault) ?? list[0];
        setFirst((f) => (f !== null && list.some((m) => m.id === f) ? f : (one?.id ?? null)));
        setSecond((s) => {
          if (s !== null && s !== one?.id && list.some((m) => m.id === s)) return s;
          return list.find((m) => m.id !== one?.id)?.id ?? null;
        });
      },
      (e: unknown) => {
        setModelsError(errorText(e));
      },
    );
  }, []);

  const loadHistory = useCallback(() => {
    commands.listCompares().then(
      (items) => {
        setHistory(items);
        setHistoryError(null);
      },
      (e: unknown) => {
        setHistoryError(errorText(e));
      },
    );
  }, []);

  const onStartScreen = openId === null && pendingPrompt === null;
  useEffect(() => {
    if (onStartScreen) loadModels();
  }, [onStartScreen, loadModels]);
  // The list is read again when a run ends, so a finished one shows.
  useEffect(() => {
    if (onStartScreen) loadHistory();
  }, [onStartScreen, loadHistory, snap.active]);

  const start = async () => {
    if (first === null || second === null) return;
    const text = prompt.trim();
    const store = compareStore();
    setStartProblem(null);
    store.beginStart();
    setPendingPrompt(text);
    setJustStarted(true);
    try {
      const id = await commands.startCompare(text, first, second);
      store.started(id);
      setOpenId(id);
      setPrompt("");
    } catch (e) {
      store.startFailed();
      setPendingPrompt(null);
      setStartProblem(errorText(e));
    }
  };

  const back = () => {
    setOpenId(null);
    setPendingPrompt(null);
    setJustStarted(false);
  };

  if (!onStartScreen) {
    // While the start's id is on its way, the run it began is the one shown.
    const id = openId ?? (snap.starting ? snap.active : null);
    return (
      <div className="compare">
        <div className="compare__page">
          <Session
            key={openId ?? "starting"}
            id={id}
            pendingPrompt={pendingPrompt}
            focusOnOpen={justStarted}
            onBack={back}
            onOpenPage={onOpenPage}
          />
        </div>
      </div>
    );
  }

  const blocked = snap.active !== null || snap.starting;

  return (
    <div className="compare">
      <div className="compare__page compare__page--narrow">
        <section className="compare-new" aria-labelledby="compare-new-title">
          <h2 id="compare-new-title" className="compare-new__title">
            New comparison
          </h2>
          <p className="compare-new__lead">
            Ask two of your models the same question and pick the better answer before you see which
            model wrote it.
          </p>
          {snap.active !== null && (
            <div className="compare-running" role="status">
              <p>A comparison is running. A new one can start when it finishes.</p>
              <button
                type="button"
                className="quiet-button"
                onClick={() => {
                  setOpenId(snap.active);
                }}
              >
                Open it
              </button>
            </div>
          )}
          {models === null ? (
            modelsError === null ? (
              <div className="settings-skeleton" aria-busy="true" aria-label="Reading your models">
                <div className="settings-skeleton__line" />
                <div className="settings-skeleton__card" />
              </div>
            ) : (
              <div className="setup-problem" role="alert">
                <p>{modelsError}</p>
                <button type="button" className="secondary-button" onClick={loadModels}>
                  Try again
                </button>
              </div>
            )
          ) : (
            <CompareStart
              models={models}
              first={first}
              second={second}
              prompt={prompt}
              blocked={blocked}
              problem={startProblem}
              onFirst={(id) => {
                setFirst(id);
                if (second === id) setSecond(models.find((m) => m.id !== id)?.id ?? null);
              }}
              onSecond={setSecond}
              onPrompt={setPrompt}
              onStart={() => void start()}
              onManage={() => {
                onManage("models");
              }}
            />
          )}
        </section>

        <History
          items={history}
          error={historyError}
          onOpen={(id) => {
            setJustStarted(false);
            setOpenId(id);
          }}
          onDelete={async (id) => {
            await commands.deleteCompare(id);
            compareStore().forget(id);
            loadHistory();
          }}
        />
      </div>
    </div>
  );
}
