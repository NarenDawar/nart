# Summon shortcut and PDF export: design

Date: 2026-12-11. Size: small. Second round of the post-1.0 feature run.
Per-project instructions moved to the files-and-folders round, where projects are introduced (owner's decision).

## Summon shortcut

- A system-wide shortcut brings Nart to the front from any app: restore if minimized, show, focus, and put the cursor in the composer of the open page. If Nart is already the focused window, the shortcut minimizes it (a toggle, like a launcher).
- Default **Alt+Shift+Space**, on. Ctrl+Shift+Space would steal VS Code's parameter hints; Ctrl+Alt+Space is Claude desktop's; Alt+Space is the Windows window menu and PowerToys Run.
- Works while Nart is running (including minimized). There is no tray; closing Nart ends it.
- Settings, new "Shortcut" section: a switch to turn it off, and a "Change" button that records the next key press. A shortcut must hold Ctrl or Alt (Shift alone would swallow typing). Esc cancels recording.
- If another app already holds the shortcut, Windows refuses it: Settings says so and asks for another one. The saved choice stays; it is retried at each launch.
- Engine: `tauri-plugin-global-shortcut` (official), registered from Rust only. No JS permission is granted.
- Stored in the settings table as `summon_shortcut`: a string; `""` means off; missing means the default. In passphrase mode the store is locked at launch, so the saved shortcut is registered after unlock.

## PDF export

- Page menu (dropdown and right-click) gets **Print or save as PDF**; Ctrl+P on an open page does the same. It opens that page, then the system print dialog, where "Microsoft Print to PDF" saves a file. No new dependency; the PDF matches what the page shows.
- A print stylesheet shows only the page: title, then every message of the active branch, in light colors, no sidebar, composer, status bar, ink margin, buttons or branch arrows. Long code blocks wrap instead of being cut.
- A reply's thinking prints as its collapsed "Thought for N s" line only (the Markdown export keeps the full text).
- The document title is the page title while printing, so the suggested file name is the page's.

## Calls made by Claude (owner to check)

- Alt+Shift+Space as default, and on by default.
- Toggle-minimize when already focused.
- Thinking left out of the PDF.
