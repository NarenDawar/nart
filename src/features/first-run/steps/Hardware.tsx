import { useCallback, useEffect, useState } from "react";
import { commands, type HardwareView, type ModelCard } from "../../../ipc/bindings";
import { errorText } from "../../../ipc/errors";
import { formatBytes } from "../format";

export function Hardware({ onPick }: { onPick: (m: ModelCard) => void }) {
  const [view, setView] = useState<HardwareView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [choosing, setChoosing] = useState(false);
  const [chosenId, setChosenId] = useState<string | null>(null);

  const request = useCallback(() => {
    let live = true;
    commands.hardwareReport().then(
      (v) => {
        if (live) setView(v);
      },
      (e: unknown) => {
        if (live) setError(errorText(e));
      },
    );
    return () => {
      live = false;
    };
  }, []);

  useEffect(request, [request]);

  const load = () => {
    setError(null);
    request();
  };

  const all = view ? [view.recommended, ...view.alternatives] : [];
  const chosen = all.find((m) => m.id === chosenId) ?? view?.recommended ?? null;
  const tight =
    view && chosen && view.freeDiskBytes !== null && view.freeDiskBytes < chosen.sizeBytes;

  return (
    <section className="setup-step" aria-labelledby="hw-title">
      <h1 id="hw-title" className="setup-step__title" tabIndex={-1}>
        What this PC can run
      </h1>
      {error !== null ? (
        <div className="setup-problem" role="alert">
          <p>{error}</p>
          <button type="button" className="secondary-button" onClick={load}>
            Try again
          </button>
        </div>
      ) : !view || !chosen ? (
        <div className="setup-skeleton" aria-busy="true" aria-label="Looking at this PC">
          <div className="setup-skeleton__line" />
          <div className="setup-skeleton__line setup-skeleton__line--short" />
          <div className="setup-skeleton__card" />
        </div>
      ) : (
        <>
          <p className="setup-step__lead">{view.summary}</p>
          <section className="model-card" aria-labelledby="model-card-name">
            <h2 id="model-card-name" className="model-card__name">
              {chosen.name}
            </h2>
            <p className="model-card__blurb">{chosen.blurb}</p>
            <p className="model-card__meta">
              <span>{formatBytes(chosen.sizeBytes)} download</span>
              <span>{chosen.license} license</span>
            </p>
            {chosen.id === view.recommended.id && (
              <p className="model-card__reason">{view.recommendation.reason}</p>
            )}
            {tight && (
              <p className="model-card__warning">
                This drive has {formatBytes(view.freeDiskBytes ?? 0)} free, and this model needs
                about {formatBytes(chosen.sizeBytes)}. Free up some space before downloading.
              </p>
            )}
          </section>

          {choosing && (
            <fieldset className="model-choice">
              <legend className="model-choice__legend">Pick a model</legend>
              {all.map((m) => (
                <label key={m.id} className="model-choice__option">
                  <input
                    type="radio"
                    name="model"
                    value={m.id}
                    checked={m.id === chosen.id}
                    onChange={() => {
                      setChosenId(m.id);
                    }}
                  />
                  <span className="model-choice__text">
                    <span className="model-choice__name">
                      {m.name}
                      {m.id === view.recommended.id && (
                        <span className="model-choice__tag"> Suggested for this PC</span>
                      )}
                    </span>
                    <span className="model-choice__detail">
                      {m.blurb} {formatBytes(m.sizeBytes)}.
                    </span>
                  </span>
                </label>
              ))}
            </fieldset>
          )}

          <div className="setup-step__actions">
            <button
              type="button"
              className="primary-button"
              onClick={() => {
                onPick(chosen);
              }}
            >
              Download {chosen.name}
            </button>
            {!choosing && all.length > 1 && (
              <button
                type="button"
                className="quiet-button"
                onClick={() => {
                  setChoosing(true);
                }}
              >
                Choose another
              </button>
            )}
          </div>
        </>
      )}
    </section>
  );
}
