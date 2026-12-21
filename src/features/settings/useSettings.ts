import { useCallback, useEffect, useState } from "react";
import { setAppearance } from "../../app/appearance";
import { commands, type SettingsPatch, type SettingsView } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

/** Every field null: the patch leaves it alone. */
const NONE: SettingsPatch = {
  theme: null,
  textSize: null,
  readingWidth: null,
  updateChecks: null,
  showAdvanced: null,
  toolsEnabled: null,
  contextOverride: null,
  searxngUrl: null,
  voiceInputDevice: null,
  voiceReadVoice: null,
  voiceReadRate: null,
};

/**
 * The settings, loaded once and saved on every change. The page shows what
 * was saved, so a failed save leaves each control where it was and says why.
 * Appearance is applied to the page as soon as it is saved.
 */
export function useSettings() {
  const [settings, setSettings] = useState<SettingsView | null>(null);
  const [error, setError] = useState<string | null>(null);

  const fetchSettings = useCallback(() => {
    commands.getSettings().then(
      (v) => {
        setSettings(v);
        setAppearance(v);
      },
      (e: unknown) => {
        setError(errorText(e));
      },
    );
  }, []);

  useEffect(fetchSettings, [fetchSettings]);

  const reload = useCallback(() => {
    setError(null);
    fetchSettings();
  }, [fetchSettings]);

  /**
   * Saves `patch`. Returns null when it was saved, or the plain reason it was
   * not. The reason also shows at the top of the page, unless `inline` says
   * the caller shows it next to the control.
   */
  const update = useCallback(
    async (patch: Partial<SettingsPatch>, inline = false): Promise<string | null> => {
      setError(null);
      try {
        const v = await commands.updateSettings({ ...NONE, ...patch });
        setSettings(v);
        setAppearance(v);
        return null;
      } catch (e) {
        const message = errorText(e);
        if (!inline) setError(message);
        return message;
      }
    },
    [],
  );

  return { settings, error, update, reload };
}
