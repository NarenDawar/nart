Test-only updater fixtures. The private keys were made in a temp folder and deleted.

- test.key.pub: public key A (base64 minisign, as `tauri signer generate` writes it)
- payload.bin: 1 KiB of random bytes
- payload.bin.sig: payload signed with key A, `--app-version 1.2.3`
- payload.other-key.sig: the same payload signed with another key, `--app-version 1.2.3`
- legacy.key.pub / payload.no-version.sig: a third key; the payload signed without `--app-version`, so its trusted comment names no version
