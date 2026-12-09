# Privacy

## What stays on your PC

Everything you write, every reply, your presets and your settings. They are kept in an encrypted database in `%LOCALAPPDATA%\localchat`.

## How it is protected

The key that unlocks the database is held by Windows and tied to your Windows account. It is not stored in the database or in any folder you could copy.

**This protects you if** your laptop is lost or stolen, if someone copies the folder or a backup of it, or if another program or person reads the files without signing in as you.

**It does not protect you if** someone uses your unlocked Windows account, or if there is malware running as you. Either can ask Windows for the key the same way Nart does.

For more, set a passphrase in **Settings, Privacy, Lock with a passphrase**. Nart then asks for it every time it opens. If you forget it, your pages cannot be recovered, not by you and not by anyone else.

## What goes online

Nart goes online only when you start something: downloading or searching for a model, checking for or installing an update, or using a remote engine. Update checks are off unless you turn them on.

**Settings, Privacy, Network log** lists every request with the time, the website and the reason. If a request failed, the log says so.

## Your data

**Settings, Your data** has:

- **Export all as Markdown** and **Export all as JSON** write one file per page into a new folder inside the folder you choose. A single page can be exported from its menu in the sidebar. Exported files are not encrypted.
- **Delete all data** erases every page, the network log, your presets and settings, and the encryption key. Tick **Also delete downloaded models** to remove the model files too; otherwise they stay and Nart opens with an empty notebook. You type DELETE to confirm.

Uninstalling Nart keeps your data, in case you reinstall. Use **Delete all data** first if you want it gone.
