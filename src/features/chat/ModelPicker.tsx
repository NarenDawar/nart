import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  commands,
  type ConversationId,
  type InstalledView,
  type LibraryView,
  type ModelRef,
  type PageModel,
  type Preset,
  type PresetId,
  type RemoteView,
} from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { Icon } from "../../icons";
import { FitBadge } from "../library/FitBadge";
import "../library/library.css";

/** Where Settings should open when the picker sends someone there. */
export type ManageTarget = "models" | "presets";

/**
 * A page's model and preset, and the lists to pick from. Opening a page
 * never loads a model; this only reads what the page has saved.
 */
export function usePageSetup(conversationId: ConversationId | null) {
  const [shownId, setShownId] = useState(conversationId);
  const [model, setModel] = useState<PageModel | null>(null);
  const [preset, setPreset] = useState<Preset | null>(null);
  const [presets, setPresets] = useState<Preset[]>([]);
  const [library, setLibrary] = useState<LibraryView | null>(null);
  const [remote, setRemote] = useState<RemoteView | null>(null);

  // Another page: forget the old one's choices during render.
  if (shownId !== conversationId) {
    setShownId(conversationId);
    setModel(null);
    setPreset(null);
  }

  /** The page shown now; a switch that returns after the page changed is dropped. */
  const currentId = useRef(conversationId);
  useEffect(() => {
    currentId.current = conversationId;
  }, [conversationId]);

  const loadLists = useCallback(() => {
    commands.libraryView().then(setLibrary, () => undefined);
    commands.listPresets().then(setPresets, () => undefined);
    commands.remoteStatus().then(setRemote, () => undefined);
  }, []);

  useEffect(() => {
    let live = true;
    if (conversationId !== null) {
      commands.getPageModel(conversationId).then(
        (m) => {
          if (live) setModel(m);
        },
        () => undefined,
      );
      commands.getPagePreset(conversationId).then(
        (p) => {
          if (live) setPreset(p);
        },
        () => undefined,
      );
    }
    loadLists();
    return () => {
      live = false;
    };
  }, [conversationId, loadLists]);

  /** Rejects with the app's plain reason when the switch is refused. */
  const switchModel = useCallback(
    async (ref: ModelRef) => {
      if (conversationId === null) return;
      try {
        const m = await commands.setPageModel(conversationId, ref);
        if (currentId.current === conversationId) setModel(m);
      } catch (e) {
        // A refusal for a page no longer shown is not this page's problem.
        if (currentId.current === conversationId) throw e;
      }
    },
    [conversationId],
  );

  /** Reads the page's model again (after a reply, to learn whether a remote engine answered). */
  const reloadModel = useCallback(() => {
    if (conversationId === null) return;
    commands.getPageModel(conversationId).then(
      (m) => {
        if (currentId.current === conversationId) setModel(m);
      },
      () => undefined,
    );
  }, [conversationId]);

  /** Shows a page model a command returned (for the page shown now only). */
  const showModel = useCallback((forPage: ConversationId, m: PageModel) => {
    if (currentId.current === forPage) setModel(m);
  }, []);

  const switchPreset = useCallback(
    async (id: PresetId) => {
      if (conversationId === null) return;
      try {
        const p = await commands.setPagePreset(conversationId, id);
        if (currentId.current === conversationId) setPreset(p);
      } catch (e) {
        if (currentId.current === conversationId) throw e;
      }
    },
    [conversationId],
  );

  return {
    model,
    preset,
    presets,
    library,
    remote,
    loadLists,
    reloadModel,
    showModel,
    switchModel,
    switchPreset,
  };
}

export type PageSetup = ReturnType<typeof usePageSetup>;

/** The fit badge for an installed model, from the catalog entry it came from. */
function badgeFor(m: InstalledView, library: LibraryView) {
  const entry = library.catalog.find((c) => c.model.name === m.name);
  return entry
    ? { fit: entry.badge, label: entry.badgeLabel }
    : { fit: null, label: "Fit unknown" };
}

const REMOTE = "remote";

function ModelMenu({
  setup,
  disabled,
  onPick,
  onManage,
}: {
  setup: PageSetup;
  disabled: boolean;
  onPick: (ref: ModelRef) => void;
  onManage?: (where: ManageTarget) => void;
}) {
  const { model, library, remote } = setup;
  const installed = library?.installed ?? [];
  const defaultId = installed.find((m) => m.isDefault)?.id ?? null;
  const currentId =
    model === null || !model.available
      ? ""
      : model.place === "remote"
        ? REMOTE
        : String(model.modelId ?? defaultId ?? "");
  const name = model?.name ?? installed.find((m) => m.isDefault)?.name ?? "Model";

  return (
    <DropdownMenu.Root
      onOpenChange={(open) => {
        // Pick up models downloaded since the page opened.
        if (open) setup.loadLists();
      }}
    >
      <DropdownMenu.Trigger asChild>
        <button
          type="button"
          className="picker__trigger"
          aria-label={`Model for this page: ${name}`}
          title="Choose the model this page writes with"
          disabled={disabled || model === null}
          data-unavailable={model !== null && !model.available ? "true" : undefined}
        >
          <span className="picker__value">{name}</span>
          <Icon.Chevron size={13} className="picker__chevron" />
        </button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          className="menu picker-menu"
          side="top"
          align="start"
          sideOffset={6}
          collisionPadding={12}
        >
          <DropdownMenu.Label className="picker-menu__label">On this computer</DropdownMenu.Label>
          <DropdownMenu.RadioGroup
            value={currentId}
            onValueChange={(v) => {
              if (v === currentId) return;
              if (v === REMOTE) {
                if (remote) onPick({ kind: "remote", engineId: remote.id, model: remote.model });
                return;
              }
              onPick({ kind: "local", modelId: Number(v) });
            }}
          >
            {installed.map((m) => {
              const badge = library ? badgeFor(m, library) : { fit: null, label: "Fit unknown" };
              return (
                <DropdownMenu.RadioItem
                  key={m.id}
                  value={String(m.id)}
                  className="menu__item picker-menu__item"
                  disabled={!m.filePresent}
                >
                  <span className="picker-menu__check">
                    <DropdownMenu.ItemIndicator>
                      <Icon.Check size={14} />
                    </DropdownMenu.ItemIndicator>
                  </span>
                  <span className="picker-menu__name">{m.name}</span>
                  {m.filePresent ? (
                    <FitBadge fit={badge.fit} label={badge.label} />
                  ) : (
                    <span className="picker-menu__aside">File missing</span>
                  )}
                </DropdownMenu.RadioItem>
              );
            })}
            {installed.length === 0 && (
              <p className="picker-menu__empty">No models on this computer yet.</p>
            )}
            <DropdownMenu.Separator className="picker-menu__rule" />
            <DropdownMenu.Label className="picker-menu__label">Remote</DropdownMenu.Label>
            {remote && remote.model !== "" ? (
              <DropdownMenu.RadioItem
                value={REMOTE}
                className="menu__item picker-menu__item"
                disabled={remote.reachable === false && currentId !== REMOTE}
              >
                <span className="picker-menu__check">
                  <DropdownMenu.ItemIndicator>
                    <Icon.Check size={14} />
                  </DropdownMenu.ItemIndicator>
                </span>
                <span className="picker-menu__name">{remote.model}</span>
                <span className="picker-menu__aside">
                  {remote.reachable === false ? "Not connected" : "Runs on your remote engine"}
                </span>
              </DropdownMenu.RadioItem>
            ) : (
              <DropdownMenu.Item className="menu__item picker-menu__item" disabled>
                <span className="picker-menu__check" />
                <span className="picker-menu__name">Remote engine</span>
                <span className="picker-menu__aside">Not connected</span>
              </DropdownMenu.Item>
            )}
          </DropdownMenu.RadioGroup>
          {onManage && (
            <>
              <DropdownMenu.Separator className="picker-menu__rule" />
              <DropdownMenu.Item
                className="menu__item picker-menu__item"
                onSelect={() => {
                  onManage("models");
                }}
              >
                <span className="picker-menu__check" />
                <span className="picker-menu__name">Download or manage models</span>
              </DropdownMenu.Item>
            </>
          )}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

function PresetMenu({
  setup,
  disabled,
  onPick,
  onManage,
}: {
  setup: PageSetup;
  disabled: boolean;
  onPick: (id: PresetId) => void;
  onManage?: (where: ManageTarget) => void;
}) {
  const { preset, presets } = setup;
  const current = preset === null ? "" : String(preset.id);
  const name = preset?.name ?? "Preset";
  return (
    <DropdownMenu.Root
      onOpenChange={(open) => {
        if (open) setup.loadLists();
      }}
    >
      <DropdownMenu.Trigger asChild>
        <button
          type="button"
          className="picker__trigger"
          aria-label={`Preset for this page: ${name}`}
          title="Choose the preset this page writes with"
          disabled={disabled || preset === null}
        >
          <span className="picker__value">{name}</span>
          <Icon.Chevron size={13} className="picker__chevron" />
        </button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          className="menu picker-menu"
          side="top"
          align="start"
          sideOffset={6}
          collisionPadding={12}
        >
          <DropdownMenu.Label className="picker-menu__label">Presets</DropdownMenu.Label>
          <DropdownMenu.RadioGroup
            value={current}
            onValueChange={(v) => {
              if (v !== current) onPick(Number(v));
            }}
          >
            {presets.map((p) => (
              <DropdownMenu.RadioItem
                key={p.id}
                value={String(p.id)}
                className="menu__item picker-menu__item"
              >
                <span className="picker-menu__check">
                  <DropdownMenu.ItemIndicator>
                    <Icon.Check size={14} />
                  </DropdownMenu.ItemIndicator>
                </span>
                <span className="picker-menu__name">{p.name}</span>
                {p.builtin && <span className="picker-menu__aside">Built in</span>}
              </DropdownMenu.RadioItem>
            ))}
          </DropdownMenu.RadioGroup>
          {onManage && (
            <>
              <DropdownMenu.Separator className="picker-menu__rule" />
              <DropdownMenu.Item
                className="menu__item picker-menu__item"
                onSelect={() => {
                  onManage("presets");
                }}
              >
                <span className="picker-menu__check" />
                <span className="picker-menu__name">Edit presets</span>
              </DropdownMenu.Item>
            </>
          )}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

/**
 * The model and preset a page writes with, under its message box. Closed
 * to changes while the page writes a reply; the app refuses a switch then.
 */
export function ModelPicker({
  conversationId,
  setup,
  disabled,
  onSwitched,
  onError,
  onManage,
}: {
  conversationId: ConversationId | null;
  setup: PageSetup;
  disabled: boolean;
  /** The switch was saved and a marker added to the page. */
  onSwitched: () => void;
  onError: (message: string) => void;
  onManage?: (where: ManageTarget) => void;
}) {
  const [working, setWorking] = useState(false);

  if (conversationId === null) {
    const name = setup.library?.installed.find((m) => m.isDefault)?.name;
    return name === undefined ? null : (
      <p className="picker picker--new">
        New pages start with {name}. You can switch after the first message.
      </p>
    );
  }

  const run = (what: Promise<void>) => {
    setWorking(true);
    void what
      .then(onSwitched, (e: unknown) => {
        onError(errorText(e));
      })
      .finally(() => {
        setWorking(false);
      });
  };

  const off = disabled || working;
  return (
    <div className="picker" role="group" aria-label="Model and preset for this page">
      <ModelMenu
        setup={setup}
        disabled={off}
        onManage={onManage}
        onPick={(ref) => {
          run(setup.switchModel(ref));
        }}
      />
      <PresetMenu
        setup={setup}
        disabled={off}
        onManage={onManage}
        onPick={(id) => {
          run(setup.switchPreset(id));
        }}
      />
    </div>
  );
}
