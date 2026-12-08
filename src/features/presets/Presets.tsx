import * as AlertDialog from "@radix-ui/react-alert-dialog";
import { open, save } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useId, useState } from "react";
import { commands, type Preset, type PresetId, type PresetInput } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import "./presets.css";

/** The number fields, in the order they show. Ranges match the app's checks. */
const NUMBERS = [
  {
    key: "temperature",
    label: "Temperature",
    help: "Lower keeps replies steady and predictable. Higher makes them more varied. 0 to 2.",
    min: 0,
    max: 2,
    step: 0.05,
    advanced: false,
  },
  {
    key: "topP",
    label: "Top P",
    help: "Only the likeliest words that add up to this share are considered. 0 to 1.",
    min: 0,
    max: 1,
    step: 0.05,
    advanced: true,
  },
  {
    key: "topK",
    label: "Top K",
    help: "Only this many of the likeliest words are considered. 0 turns it off. 0 to 200.",
    min: 0,
    max: 200,
    step: 1,
    advanced: true,
  },
  {
    key: "minP",
    label: "Min P",
    help: "Words much less likely than the best one are left out. 0 to 1.",
    min: 0,
    max: 1,
    step: 0.01,
    advanced: true,
  },
  {
    key: "repeatPenalty",
    label: "Repeat penalty",
    help: "Above 1 makes the model less likely to repeat itself. 1 to 2.",
    min: 1,
    max: 2,
    step: 0.05,
    advanced: true,
  },
  {
    key: "maxTokens",
    label: "Longest reply (tokens)",
    help: "Leave empty to let the room left on the page decide. 16 to 1024.",
    min: 16,
    max: 1024,
    step: 16,
    advanced: true,
  },
  {
    key: "contextSize",
    label: "Context size (tokens)",
    help: "How much a page can hold before older messages are condensed. Leave empty to use the size from Settings, or the automatic one. It takes effect the next time the model loads, not on a model that is already running. 512 to 131072.",
    min: 512,
    max: 131072,
    step: 1024,
    advanced: true,
  },
] as const;

type NumberKey = (typeof NUMBERS)[number]["key"];
type Draft = { name: string; systemPrompt: string } & Record<NumberKey, string>;

function toDraft(p: Preset): Draft {
  const s = (v: number | null) => (v === null ? "" : String(v));
  return {
    name: p.name,
    systemPrompt: p.systemPrompt,
    temperature: s(p.temperature),
    topP: s(p.topP),
    topK: s(p.topK),
    minP: s(p.minP),
    repeatPenalty: s(p.repeatPenalty),
    maxTokens: s(p.maxTokens),
    contextSize: s(p.contextSize),
  };
}

/** The draft as the app takes it, or the plain reason it cannot be. */
function toInput(id: PresetId, d: Draft): PresetInput | string {
  const out: PresetInput = {
    id,
    name: d.name,
    systemPrompt: d.systemPrompt,
    temperature: null,
    topP: null,
    topK: null,
    minP: null,
    repeatPenalty: null,
    maxTokens: null,
    contextSize: null,
  };
  for (const f of NUMBERS) {
    const text = d[f.key].trim();
    if (text === "") continue;
    const n = Number(text);
    if (!Number.isFinite(n)) return `${f.label} must be a number. Change it, or leave it empty.`;
    out[f.key] = n;
  }
  return out;
}

function safeFileName(name: string): string {
  const base = name
    .replace(/[^\p{L}\p{N} _.-]+/gu, " ")
    .replace(/\s+/g, " ")
    .trim();
  return base === "" ? "preset" : base.slice(0, 60);
}

function NumberField({
  field,
  value,
  readOnly,
  onChange,
}: {
  field: (typeof NUMBERS)[number];
  value: string;
  readOnly: boolean;
  onChange: (v: string) => void;
}) {
  const id = useId();
  return (
    <div className="preset-field preset-field--number">
      <label className="preset-field__label" htmlFor={id}>
        {field.label}
      </label>
      <input
        id={id}
        className="preset-field__input preset-field__input--number"
        type="number"
        inputMode="decimal"
        min={field.min}
        max={field.max}
        step={field.step}
        placeholder="Default"
        readOnly={readOnly}
        aria-describedby={`${id}-help`}
        value={value}
        onChange={(e) => {
          onChange(e.target.value);
        }}
      />
      <p className="preset-field__help" id={`${id}-help`}>
        {field.help}
      </p>
    </div>
  );
}

function DeletePreset({ preset, onDeleted }: { preset: Preset; onDeleted: () => void }) {
  const [openDialog, setOpenDialog] = useState(false);
  const [working, setWorking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  const confirm = async () => {
    setWorking(true);
    setProblem(null);
    try {
      await commands.deletePreset(preset.id);
      setOpenDialog(false);
      onDeleted();
    } catch (e) {
      setProblem(errorText(e));
    } finally {
      setWorking(false);
    }
  };

  return (
    <AlertDialog.Root
      open={openDialog}
      onOpenChange={(next) => {
        if (working) return;
        setOpenDialog(next);
        if (!next) setProblem(null);
      }}
    >
      <AlertDialog.Trigger className="quiet-button preset-delete">Delete</AlertDialog.Trigger>
      <AlertDialog.Portal>
        <AlertDialog.Overlay className="dialog__overlay" />
        <AlertDialog.Content className="dialog">
          <AlertDialog.Title className="dialog__title">
            Delete the preset {preset.name}?
          </AlertDialog.Title>
          <AlertDialog.Description className="dialog__body">
            It is removed from this computer. A preset that a page still uses can&rsquo;t be
            deleted, so switch those pages to another preset first. This cannot be undone.
          </AlertDialog.Description>
          {problem !== null && (
            <p className="dialog__problem" role="alert">
              {problem}
            </p>
          )}
          <div className="dialog__actions">
            <AlertDialog.Cancel className="text-button" disabled={working}>
              Keep it
            </AlertDialog.Cancel>
            <button
              type="button"
              className="danger-button"
              disabled={working}
              onClick={() => void confirm()}
            >
              Delete preset
            </button>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

function Editor({
  preset,
  showAdvanced,
  onShowAdvanced,
  onSaved,
  onDuplicated,
  onDeleted,
}: {
  preset: Preset;
  showAdvanced: boolean;
  onShowAdvanced: (on: boolean) => void;
  onSaved: (p: Preset) => void;
  onDuplicated: (p: Preset) => void;
  onDeleted: () => void;
}) {
  const [draft, setDraft] = useState(() => toDraft(preset));
  const [working, setWorking] = useState(false);
  const [note, setNote] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const nameId = useId();
  const promptId = useId();
  const advId = useId();
  const readOnly = preset.builtin;

  const set = (key: keyof Draft, value: string) => {
    setDraft((d) => ({ ...d, [key]: value }));
    setNote("");
  };

  const run = async (what: () => Promise<void>) => {
    setWorking(true);
    setProblem(null);
    setNote("");
    try {
      await what();
    } catch (e) {
      setProblem(errorText(e));
    } finally {
      setWorking(false);
    }
  };

  const savePreset = () =>
    run(async () => {
      const input = toInput(preset.id, draft);
      if (typeof input === "string") {
        setProblem(input);
        return;
      }
      const saved = await commands.savePreset(input);
      setDraft(toDraft(saved));
      setNote("Saved.");
      onSaved(saved);
    });

  const duplicate = () =>
    run(async () => {
      onDuplicated(await commands.duplicatePreset(preset.id));
    });

  const exportIt = () =>
    run(async () => {
      const path = await save({
        title: "Export this preset",
        defaultPath: `${safeFileName(preset.name)}.json`,
        filters: [{ name: "Preset", extensions: ["json"] }],
      });
      if (path === null) return;
      await commands.exportPreset(preset.id, path);
      setNote(`Saved ${path.split(/[/\\]/).pop() ?? path}.`);
    });

  const numberFields = (advanced: boolean) =>
    NUMBERS.filter((f) => f.advanced === advanced).map((f) => (
      <NumberField
        key={f.key}
        field={f}
        value={draft[f.key]}
        readOnly={readOnly}
        onChange={(v) => {
          set(f.key, v);
        }}
      />
    ));

  return (
    <div className="preset-editor" aria-label={`Preset ${preset.name}`} role="group">
      {readOnly ? (
        <p className="preset-editor__builtin">
          <strong>{preset.name}</strong> is built in, so it can&rsquo;t be changed. Duplicate it to
          make your own version.
        </p>
      ) : (
        <div className="preset-field">
          <label className="preset-field__label" htmlFor={nameId}>
            Name
          </label>
          <input
            id={nameId}
            className="preset-field__input"
            type="text"
            maxLength={60}
            autoComplete="off"
            value={draft.name}
            onChange={(e) => {
              set("name", e.target.value);
            }}
          />
        </div>
      )}

      <div className="preset-field">
        <label className="preset-field__label" htmlFor={promptId}>
          System prompt
        </label>
        <p className="preset-field__help" id={`${promptId}-help`}>
          What the model is told before every message on a page that uses this preset.
        </p>
        <textarea
          id={promptId}
          className="preset-field__input preset-field__textarea"
          rows={4}
          maxLength={8000}
          readOnly={readOnly}
          aria-describedby={`${promptId}-help`}
          value={draft.systemPrompt}
          onChange={(e) => {
            set("systemPrompt", e.target.value);
          }}
        />
      </div>

      <div className="preset-numbers">{numberFields(false)}</div>

      <div className="preset-advanced">
        <label className="switch-row preset-advanced__row">
          <input
            type="checkbox"
            role="switch"
            className="switch"
            checked={showAdvanced}
            aria-describedby={advId}
            onChange={(e) => {
              onShowAdvanced(e.target.checked);
            }}
          />
          <span className="setting__label">Show advanced</span>
        </label>
        <p className="setting__help preset-advanced__help" id={advId}>
          Sampling and size settings for people who want to tune how the model writes. Empty fields
          use the model&rsquo;s own defaults.
        </p>
      </div>

      {showAdvanced && <div className="preset-numbers">{numberFields(true)}</div>}

      <div className="preset-actions">
        {!readOnly && (
          <button
            type="button"
            className="primary-button"
            disabled={working}
            onClick={() => void savePreset()}
          >
            Save preset
          </button>
        )}
        <button
          type="button"
          className="secondary-button"
          disabled={working}
          onClick={() => void duplicate()}
        >
          Duplicate
        </button>
        <button
          type="button"
          className="secondary-button"
          disabled={working}
          onClick={() => void exportIt()}
        >
          Export
        </button>
        {!readOnly && <DeletePreset preset={preset} onDeleted={onDeleted} />}
      </div>
      <p className="settings-note" role="status">
        {note}
      </p>
      {problem !== null && (
        <p className="settings-problem" role="alert">
          {problem}
        </p>
      )}
    </div>
  );
}

/**
 * Settings, Presets: the built-in and your own sets of instructions and
 * sampling settings. Each page picks one under its message box.
 */
export function Presets({
  showAdvanced,
  onShowAdvanced,
}: {
  showAdvanced: boolean;
  onShowAdvanced: (on: boolean) => void;
}) {
  const [list, setList] = useState<Preset[] | null>(null);
  const [selected, setSelected] = useState<PresetId | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState("");
  const groupId = useId();

  const load = useCallback(
    (select?: PresetId): Promise<void> =>
      commands.listPresets().then(
        (all) => {
          setList(all);
          setError(null);
          setSelected((cur) => {
            const want = select ?? cur;
            return all.some((p) => p.id === want) ? want : (all[0]?.id ?? null);
          });
        },
        (e: unknown) => {
          setError(errorText(e));
        },
      ),
    [],
  );

  useEffect(() => {
    void load();
  }, [load]);

  const importOne = async () => {
    setError(null);
    setNote("");
    try {
      const path = await open({
        title: "Import a preset",
        multiple: false,
        directory: false,
        filters: [{ name: "Preset", extensions: ["json"] }],
      });
      if (typeof path !== "string") return;
      const added = await commands.importPreset(path);
      setNote(`Added ${added.name}.`);
      await load(added.id);
    } catch (e) {
      setError(errorText(e));
    }
  };

  if (list === null) {
    return error === null ? (
      <div className="settings-skeleton" aria-busy="true" aria-label="Reading your presets">
        <div className="settings-skeleton__line" />
        <div className="settings-skeleton__line settings-skeleton__line--short" />
      </div>
    ) : (
      <div className="setup-problem" role="alert">
        <p>{error}</p>
        <button type="button" className="secondary-button" onClick={() => void load()}>
          Try again
        </button>
      </div>
    );
  }

  const current = list.find((p) => p.id === selected) ?? null;

  const create = async () => {
    setError(null);
    setNote("");
    let name = "New preset";
    for (let n = 2; list.some((p) => p.name === name); n++) name = `New preset ${String(n)}`;
    try {
      const made = await commands.savePreset({
        id: null,
        name,
        systemPrompt: "",
        temperature: null,
        topP: null,
        topK: null,
        minP: null,
        repeatPenalty: null,
        maxTokens: null,
        contextSize: null,
      });
      setNote(`Made ${made.name}. Name it and write its prompt below.`);
      await load(made.id);
    } catch (e) {
      setError(errorText(e));
    }
  };

  return (
    <div className="presets">
      <div className="presets__head">
        <p className="presets__label" id={groupId}>
          Your presets
        </p>
        <div className="presets__tools">
          <button type="button" className="quiet-button" onClick={() => void create()}>
            New preset
          </button>
          <button type="button" className="quiet-button" onClick={() => void importOne()}>
            Import a preset
          </button>
        </div>
      </div>
      <div className="preset-list" role="radiogroup" aria-labelledby={groupId}>
        {list.map((p) => (
          <label key={p.id} className="preset-list__option">
            <input
              type="radio"
              name={groupId}
              value={p.id}
              checked={p.id === selected}
              onChange={() => {
                setSelected(p.id);
                setNote("");
              }}
            />
            <span className="preset-list__name">{p.name}</span>
            {p.builtin && <span className="preset-list__tag">Built in</span>}
          </label>
        ))}
      </div>
      <p className="settings-note" role="status">
        {note}
      </p>
      {error !== null && (
        <p className="settings-problem" role="alert">
          {error}
        </p>
      )}
      {current !== null && (
        <Editor
          key={current.id}
          preset={current}
          showAdvanced={showAdvanced}
          onShowAdvanced={onShowAdvanced}
          onSaved={(p) => {
            setList((l) => l?.map((x) => (x.id === p.id ? p : x)) ?? l);
          }}
          onDuplicated={(p) => {
            setNote(`Made ${p.name}. Change it below.`);
            void load(p.id);
          }}
          onDeleted={() => {
            setSelected(null);
            void load();
          }}
        />
      )}
    </div>
  );
}
