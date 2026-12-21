import { useEffect, useId, useState } from "react";
import { APP_NAME } from "../../brand";
import { commands, type ReadingWidth, type TextSize, type ThemeChoice } from "../../ipc/bindings";
import { read } from "../voice/reader";
import { useSpeechModel } from "../voice/useSpeechModel";
import { Connections } from "../connections/Connections";
import { Library } from "../library/Library";
import { Presets } from "../presets/Presets";
import { RemoteSettings } from "../remote/RemoteSettings";
import { About } from "./About";
import { AboutYou } from "./AboutYou";
import { DataControls } from "./DataControls";
import { FasterEngine } from "./FasterEngine";
import { PassphraseControls } from "./PassphraseControls";
import { NetworkLog } from "./NetworkLog";
import { SummonShortcut } from "./SummonShortcut";
import { Switch } from "./Switch";
import { Updates } from "./Updates";
import { useSettings } from "./useSettings";
import type { UpdateState } from "./useUpdate";
import "../first-run/firstRun.css";
import "../conversations/conversations.css";
import "./settings.css";

/** The context size range the engine accepts (see `engine::context`). */
export const MIN_CONTEXT = 2048;
export const MAX_CONTEXT = 131072;

const VOICE_SAMPLE = "This is how Nart sounds when it reads a reply.";
const SPEECH_MODEL_BYTES = 59_707_625;

function localVoiceNames(): string[] {
  const speech = (window as { speechSynthesis?: Partial<SpeechSynthesis> }).speechSynthesis;
  if (speech === undefined || typeof speech.getVoices !== "function") return [];
  const names = speech
    .getVoices()
    .filter((v) => v.localService)
    .map((v) => v.name);
  return Array.from(new Set(names));
}

function useLocalVoices(): string[] {
  const [names, setNames] = useState<string[]>(localVoiceNames);
  useEffect(() => {
    const speech = (window as { speechSynthesis?: Partial<SpeechSynthesis> }).speechSynthesis;
    if (speech === undefined) return;
    const add = speech.addEventListener;
    if (add === undefined) return;
    const remove = speech.removeEventListener;
    const load = () => {
      setNames(localVoiceNames());
    };
    add.call(speech, "voiceschanged", load);
    return () => {
      remove?.call(speech, "voiceschanged", load);
    };
  }, []);
  return names;
}

function useMicrophones(): string[] {
  const [names, setNames] = useState<string[]>([]);
  useEffect(() => {
    let live = true;
    try {
      void Promise.resolve(commands.listMicrophones()).then(
        (list) => {
          if (live) setNames(list);
        },
        () => undefined,
      );
    } catch {
      // Not inside the app: no microphones to list.
    }
    return () => {
      live = false;
    };
  }, []);
  return names;
}

interface VoicePatch {
  voiceInputDevice?: string;
  voiceReadVoice?: string;
  voiceReadRate?: number;
}

function VoiceSettings({
  inputDevice,
  readVoice,
  readRate,
  onSave,
}: {
  inputDevice: string;
  readVoice: string;
  readRate: number | null;
  onSave: (patch: VoicePatch) => void;
}) {
  const microphones = useMicrophones();
  const voices = useLocalVoices();
  const speech = useSpeechModel();
  const micId = useId();
  const voiceId = useId();
  const rateId = useId();
  const rate = readRate ?? 1;
  const model = speech.status;
  const installed = model?.installed ?? false;
  const sizeMb = Math.ceil((model?.sizeBytes ?? SPEECH_MODEL_BYTES) / 1_000_000);
  const progress = speech.progress;
  const downloading =
    progress !== null ? progress.state === "running" : (model?.downloading ?? false);
  const pct =
    progress !== null && progress.total !== null && progress.total > 0
      ? Math.min(100, Math.round((progress.downloaded / progress.total) * 100))
      : 0;
  const voiceOptions =
    readVoice !== "" && !voices.includes(readVoice) ? [...voices, readVoice] : voices;

  return (
    <>
      <div className="setting">
        <label className="setting__label" htmlFor={micId}>
          Microphone
        </label>
        <select
          id={micId}
          className="settings-select"
          value={inputDevice}
          onChange={(e) => {
            onSave({ voiceInputDevice: e.target.value });
          }}
        >
          <option value="">System default</option>
          {microphones.map((m) => (
            <option key={m} value={m}>
              {m}
            </option>
          ))}
        </select>
      </div>

      <div className="setting">
        <div>
          <span className="setting__label">Speech model</span>
          <p className="setting__help">
            {installed
              ? `Installed · ${String(sizeMb)} MB`
              : `Not downloaded · ${String(sizeMb)} MB`}
          </p>
        </div>
        {downloading ? (
          <button type="button" className="quiet-button" onClick={speech.cancel}>
            Cancel
          </button>
        ) : !installed ? (
          <button type="button" className="secondary-button" onClick={speech.download}>
            Download
          </button>
        ) : null}
      </div>
      {speech.error !== null && (
        <p className="settings-problem" role="alert">
          {speech.error}
        </p>
      )}
      {downloading && (
        <>
          <p className="setting__help" role="status">
            Downloading the speech model: {pct}%
          </p>
          <progress
            className="voice-model__progress"
            aria-label="Speech model download"
            max={
              progress !== null && progress.total !== null && progress.total > 0
                ? progress.total
                : 1
            }
            value={progress?.downloaded ?? 0}
          />
        </>
      )}

      <div className="setting">
        <label className="setting__label" htmlFor={voiceId}>
          Reading voice
        </label>
        <select
          id={voiceId}
          className="settings-select"
          value={readVoice}
          onChange={(e) => {
            onSave({ voiceReadVoice: e.target.value });
          }}
        >
          <option value="">Automatic</option>
          {voiceOptions.map((v) => (
            <option key={v} value={v}>
              {v}
            </option>
          ))}
        </select>
      </div>

      <div className="setting">
        <label className="setting__label" htmlFor={rateId}>
          Reading speed
        </label>
        <span className="voice-rate">
          <input
            id={rateId}
            type="range"
            min={0.5}
            max={2}
            step={0.1}
            value={rate}
            onChange={(e) => {
              onSave({ voiceReadRate: Number(e.target.value) });
            }}
          />
          <span className="voice-rate__value">{`${rate.toFixed(1)}×`}</span>
        </span>
      </div>

      <div className="settings-actions">
        <button
          type="button"
          className="secondary-button"
          onClick={() => {
            read("voice-test", VOICE_SAMPLE, readVoice, rate);
          }}
        >
          Test voice
        </button>
      </div>
    </>
  );
}

function Choice<T extends string>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: T;
  options: readonly { value: T; label: string }[];
  onChange: (v: T) => void;
}) {
  const id = useId();
  return (
    <div className="setting">
      <span className="setting__label" id={id}>
        {label}
      </span>
      <div className="segmented" role="radiogroup" aria-labelledby={id}>
        {options.map((o) => (
          <label key={o.value} className="segmented__option">
            <input
              type="radio"
              name={id}
              value={o.value}
              checked={value === o.value}
              onChange={() => {
                onChange(o.value);
              }}
            />
            <span>{o.label}</span>
          </label>
        ))}
      </div>
    </div>
  );
}

const THEMES: readonly { value: ThemeChoice; label: string }[] = [
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
  { value: "system", label: "Match system" },
];
const SIZES: readonly { value: TextSize; label: string }[] = [
  { value: "small", label: "Small" },
  { value: "medium", label: "Medium" },
  { value: "large", label: "Large" },
];
const WIDTHS: readonly { value: ReadingWidth; label: string }[] = [
  { value: "narrow", label: "Narrow" },
  { value: "medium", label: "Medium" },
  { value: "wide", label: "Wide" },
];

function ContextSize({
  value,
  onSave,
}: {
  value: number | null;
  /** 0 means automatic. Resolves to null when saved, else the reason. */
  onSave: (tokens: number) => Promise<string | null>;
}) {
  const inputId = useId();
  const helpId = useId();
  const [text, setText] = useState(value === null ? "" : String(value));
  const [problem, setProblem] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  const save = async () => {
    setSaved(false);
    const n = Number(text);
    if (text.trim() === "") {
      setProblem("Enter a size, or choose Use automatic.");
      return;
    }
    if (!Number.isInteger(n) || n < MIN_CONTEXT || n > MAX_CONTEXT) {
      setProblem(
        `Context size must be between ${String(MIN_CONTEXT)} and ${String(MAX_CONTEXT)} tokens. Enter a number in that range, or choose Use automatic.`,
      );
      return;
    }
    const failed = await onSave(n);
    setProblem(failed);
    setSaved(failed === null);
  };

  const automatic = async () => {
    setProblem(null);
    setSaved(false);
    const failed = await onSave(0);
    setProblem(failed);
    if (failed === null) setText("");
  };

  return (
    <div className="advanced-field">
      <label className="setting__label" htmlFor={inputId}>
        Context size (tokens)
      </label>
      <p className="setting__help" id={helpId}>
        How much a page can hold before older messages are condensed. Automatic picks the largest
        size that fits this computer's memory, up to 32768. A larger size lets pages grow longer,
        but uses more memory and can stop the model from loading. A preset with its own context size
        uses that instead. A change takes effect the next time the model loads, not on a model that
        is already running.
      </p>
      <div className="advanced-field__row">
        <input
          id={inputId}
          className="fresh__input advanced-field__input"
          type="number"
          inputMode="numeric"
          min={MIN_CONTEXT}
          max={MAX_CONTEXT}
          step={1024}
          placeholder="Automatic"
          aria-describedby={helpId}
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            setSaved(false);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") void save();
          }}
        />
        <button type="button" className="secondary-button" onClick={() => void save()}>
          Save size
        </button>
        <button
          type="button"
          className="quiet-button"
          disabled={value === null && text === ""}
          onClick={() => void automatic()}
        >
          Use automatic
        </button>
      </div>
      {problem !== null && (
        <p className="settings-problem" role="alert">
          {problem}
        </p>
      )}
      {saved && <p className="settings-note">Saved.</p>}
    </div>
  );
}

function SearxngField({
  value,
  onSave,
}: {
  value: string | null;
  /** An empty address goes back to DuckDuckGo. Resolves to null when saved, else the reason. */
  onSave: (url: string) => Promise<string | null>;
}) {
  const inputId = useId();
  const helpId = useId();
  const [text, setText] = useState(value ?? "");
  const [problem, setProblem] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  const save = async () => {
    setProblem(null);
    setSaved(false);
    const failed = await onSave(text.trim());
    setProblem(failed);
    setSaved(failed === null);
  };

  const clearAddress = async () => {
    setProblem(null);
    setSaved(false);
    const failed = await onSave("");
    setProblem(failed);
    if (failed === null) {
      setText("");
      setSaved(true);
    }
  };

  return (
    <div className="advanced-field">
      <label className="setting__label" htmlFor={inputId}>
        Your own SearXNG server
      </label>
      <p className="setting__help" id={helpId}>
        Web searches go to DuckDuckGo unless you add your own SearXNG server here. Your server must
        allow JSON results. When an address is saved, searches only ever go to it.
      </p>
      <div className="advanced-field__row">
        <input
          id={inputId}
          className="fresh__input advanced-field__input advanced-field__input--address"
          type="url"
          placeholder="http://localhost:8888"
          aria-describedby={helpId}
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            setSaved(false);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") void save();
          }}
        />
        <button type="button" className="secondary-button" onClick={() => void save()}>
          Save address
        </button>
        <button
          type="button"
          className="quiet-button"
          disabled={value === null && text === ""}
          onClick={() => void clearAddress()}
        >
          Use DuckDuckGo
        </button>
      </div>
      {problem !== null && (
        <p className="settings-problem" role="alert">
          {problem}
        </p>
      )}
      {saved && <p className="settings-note">Saved.</p>}
    </div>
  );
}

/** The Settings page: appearance, models, presets, privacy, your data, advanced, updates. */
export function Settings({
  onDeleted,
  focus = null,
  update: updater,
}: {
  onDeleted: (notice: string | null) => void;
  /** A section to bring into view on opening (from the page's model picker). */
  focus?: "models" | "presets" | "updates" | null;
  /** The update state, when the notebook supplies it. */
  update?: UpdateState;
}) {
  const { settings, error, update, reload } = useSettings();
  const loaded = settings !== null;

  useEffect(() => {
    if (!loaded || focus === null) return;
    const heading = document.getElementById(`set-${focus}`);
    heading?.scrollIntoView({ block: "start" });
    heading?.focus({ preventScroll: true });
  }, [loaded, focus]);

  if (settings === null) {
    return (
      <div className="settings">
        <div className="settings__page" aria-busy={error === null}>
          {error === null ? (
            <div className="settings-skeleton">
              <div className="settings-skeleton__line" />
              <div className="settings-skeleton__line settings-skeleton__line--short" />
              <div className="settings-skeleton__card" />
            </div>
          ) : (
            <div className="setup-problem" role="alert">
              <p>{error}</p>
              <button type="button" className="secondary-button" onClick={reload}>
                Try again
              </button>
            </div>
          )}
        </div>
      </div>
    );
  }

  return (
    <div className="settings">
      <div className="settings__page">
        {error !== null && (
          <p className="settings-problem settings-problem--top" role="alert">
            {error}
          </p>
        )}

        <section className="settings-section" aria-labelledby="set-appearance">
          <h2 className="settings-section__title" id="set-appearance">
            Appearance
          </h2>
          <Choice
            label="Theme"
            value={settings.theme}
            options={THEMES}
            onChange={(theme) => void update({ theme })}
          />
          <Choice
            label="Text size"
            value={settings.textSize}
            options={SIZES}
            onChange={(textSize) => void update({ textSize })}
          />
          <Choice
            label="Reading width"
            value={settings.readingWidth}
            options={WIDTHS}
            onChange={(readingWidth) => void update({ readingWidth })}
          />
        </section>

        <section className="settings-section" aria-labelledby="set-shortcut">
          <h2 className="settings-section__title" id="set-shortcut">
            Shortcut
          </h2>
          <SummonShortcut />
        </section>

        <section className="settings-section" aria-labelledby="set-about">
          <h2 className="settings-section__title" id="set-about">
            About you
          </h2>
          <AboutYou />
        </section>

        <section className="settings-section" aria-labelledby="set-models">
          <h2 className="settings-section__title" id="set-models" tabIndex={-1}>
            Models
          </h2>
          <p className="settings-section__lead">
            A model is what writes the replies. Each one runs on this computer, so a bigger model
            writes better but needs more memory and is slower.
          </p>
          <Library />
        </section>

        <section className="settings-section" aria-labelledby="set-presets">
          <h2 className="settings-section__title" id="set-presets" tabIndex={-1}>
            Presets
          </h2>
          <p className="settings-section__lead">
            A preset is what the model is told before every message, and how freely it writes. Each
            page has its own, chosen under its message box.
          </p>
          <Presets
            showAdvanced={settings.showAdvanced}
            onShowAdvanced={(showAdvanced) => void update({ showAdvanced })}
          />
        </section>

        <section className="settings-section" aria-labelledby="set-tools">
          <h2 className="settings-section__title" id="set-tools">
            Tools
          </h2>
          <Switch
            label="Let the model use tools"
            help="A calculator, the date and time, and on project pages your folder's files. Everything runs on this computer."
            checked={settings.toolsEnabled}
            onChange={(toolsEnabled) => void update({ toolsEnabled })}
          />
          <SearxngField
            value={settings.searxngUrl}
            onSave={(searxngUrl) => update({ searxngUrl }, true)}
          />
        </section>

        <section className="settings-section" aria-labelledby="set-voice">
          <h2 className="settings-section__title" id="set-voice">
            Voice
          </h2>
          <VoiceSettings
            inputDevice={settings.voiceInputDevice}
            readVoice={settings.voiceReadVoice}
            readRate={settings.voiceReadRate}
            onSave={(patch) => {
              void update(patch);
            }}
          />
        </section>

        <section className="settings-section" aria-labelledby="set-connections">
          <h2 className="settings-section__title" id="set-connections">
            Connections
          </h2>
          <Connections />
        </section>

        <section className="settings-section" aria-labelledby="set-privacy">
          <h2 className="settings-section__title" id="set-privacy">
            Privacy
          </h2>
          <p className="settings-section__lead">
            {APP_NAME} works without the internet. It only goes online when you ask it to, for
            example to download a model.
          </p>
          <NetworkLog />
          <div className="settings-sub">
            <h3 className="settings-sub__title">How your pages are protected</h3>
            <p className="settings-sub__lead">
              Your pages are kept in an encrypted file on this computer. The key that unlocks it is
              held by Windows and tied to your Windows account. It is not stored in the file or in
              any folder you could copy.
            </p>
            <p className="settings-sub__lead">
              <strong>This protects you if</strong> your laptop is lost or stolen, if someone copies
              the folder or a backup of it, or if another program or person reads the files on the
              disk without signing in as you.
            </p>
            <p className="settings-sub__lead">
              <strong>It does not protect you if</strong> someone uses your unlocked Windows
              account, or if there is malware running as you on this computer. Either one can ask
              Windows for the key the same way {APP_NAME} does.
            </p>
          </div>
          <PassphraseControls />
        </section>

        <section className="settings-section" aria-labelledby="set-data">
          <h2 className="settings-section__title" id="set-data">
            Your data
          </h2>
          <DataControls onDeleted={onDeleted} />
        </section>

        <section className="settings-section" aria-labelledby="set-advanced">
          <h2 className="settings-section__title" id="set-advanced">
            Advanced
          </h2>
          <Switch
            label="Show advanced settings"
            help="For people who want to tune how the model runs. Most people can leave this off."
            checked={settings.showAdvanced}
            onChange={(showAdvanced) => void update({ showAdvanced })}
          />
          {settings.showAdvanced && (
            <ContextSize
              value={settings.contextOverride}
              onSave={(contextOverride) => update({ contextOverride }, true)}
            />
          )}
          <FasterEngine />
          <RemoteSettings />
        </section>

        {updater !== undefined && (
          <Updates
            update={updater}
            autoCheck={settings.updateChecks}
            onAutoCheck={(updateChecks) => void update({ updateChecks })}
          />
        )}

        <About />
      </div>
    </div>
  );
}
