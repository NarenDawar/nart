# Releasing Nart

Releases are built by `.github/workflows/release.yml` when you push a tag. The workflow runs the tests, signs the installer for the updater, and leaves a **draft** release. Nothing reaches users until you publish the draft yourself.

## One-time setup

### 1. Code signing (optional)

Nart releases are not code signed for now. Windows SmartScreen shows "Windows protected your PC" the first time someone runs the installer, and they click "More info", then "Run anyway". Some antivirus programs may also flag the unsigned engine. The README and the landing page say so.

The workflow signs only when all six `AZURE_*` secrets below are set, and stops if only some of them are. Two ways to sign later:

- **SignPath Foundation** signs open-source projects for free. Apply at signpath.org. They sign from CI builds of a public repository, which is how this workflow already builds. Using it means replacing the Trusted Signing steps in the workflow with SignPath's GitHub action.
- **Microsoft Trusted Signing** (paid, monthly). Create a Trusted Signing account in the Azure portal and note its endpoint, complete identity validation, create a Public Trust certificate profile, and create an Entra ID app registration with a client secret that has the "Trusted Signing Certificate Profile Signer" role. Then add the six `AZURE_*` secrets.

### 2. Updater key

The updater only installs files signed with this key. Lose it and existing installs can never update again (see "If the updater key is lost").

```powershell
pnpm tauri signer generate -w "$HOME\.nart\updater.key"
```

Choose a strong password. Then:

1. Put the contents of `updater.key.pub` (one base64 line) into `src-tauri/src/updater/key.rs` as `UPDATE_PUBKEY` and commit it. The release workflow refuses to run while it is empty.
2. Back up `updater.key` and its password in two places that are not this PC, for example a password manager and an encrypted USB stick.
3. Never commit `updater.key`.

### 3. Repository secrets

Settings, Secrets and variables, Actions. The two `TAURI_SIGNING_*` secrets are required. The six `AZURE_*` ones are only for code signing (see step 1).

| Secret                               | Value                            |
| ------------------------------------ | -------------------------------- |
| `TAURI_SIGNING_PRIVATE_KEY`          | contents of `updater.key`        |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | its password                     |
| `AZURE_CLIENT_ID`                    | the app registration's client id |
| `AZURE_CLIENT_SECRET`                | its client secret                |
| `AZURE_TENANT_ID`                    | your tenant id                   |
| `AZURE_SIGNING_ENDPOINT`             | the account's endpoint URL       |
| `AZURE_SIGNING_ACCOUNT`              | the Trusted Signing account name |
| `AZURE_SIGNING_PROFILE`              | the certificate profile name     |

### 4. Make the repository public

Release downloads, `latest.json` and GitHub Pages need a public repository. The repository is `NarenDawar/nart` (it was `moss`; GitHub redirects the old URLs). Never create a new repository called `moss`, or that redirect breaks.

## Each release

1. Pick the version. Use `1.2.3` for stable and `1.2.3-beta.1` for the beta. Someone on a stable version is never offered a beta.
2. Write the notes in `docs/releases/v1.2.3.md`: plain text, at most 600 characters. They become both the GitHub release text and the notes Nart shows in Settings. Editing the draft on GitHub later does not change what Settings shows.
3. Set the version in three places: `package.json`, `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml`. Run `cargo check` so `Cargo.lock` updates, then `./scripts/check-release-version.ps1 -Tag v1.2.3`. Commit.
4. Tag and push:

   ```powershell
   git tag v1.2.3
   git push origin main v1.2.3
   ```

5. Wait for the Release workflow. It fails early if the tag and versions differ, the updater key is empty, or the notes are missing or too long. After the build, it checks that the app's own updater accepts the new installer, that the installer installs silently with every runtime DLL the app needs, and (with code signing on) that every `.exe` and `.dll` it installs is signed.
6. Open the draft. It should hold `Nart_<version>_x64-setup.exe`, the matching `.sig`, `latest.json` and `Nart-Setup-x64.exe`.
7. Test the draft on a separate Windows user account. Install the previous release, make a page, then run the draft's installer over it. The page must still be there and a chat must work. The in-app update cannot be tested yet, because it reads the latest published release and a draft is not one.
8. Publish. Mark it as the latest release. Do **not** tick "pre-release", even for a beta: `releases/latest` skips pre-releases, so installed copies would never see it. The version number already keeps betas away from stable users.
9. Straight away, in a copy of the previous release, use Settings, Updates, Check now, and install. If that fails, release a fixed version at once.
10. If the website changed, merge its branch now. `site/` goes live as soon as it reaches `main`, so it must not land before the release does.

## If something goes wrong

- **A bad release is out.** Publish a fixed one with a higher version. Updates never go backwards, so deleting a release does not undo it for people who already installed it.
- **The workflow failed after drafting.** Delete the draft and the tag (`git push --delete origin v1.2.3`), fix, tag again.

## If the updater key is lost

Installed copies only trust the old key, so they cannot update. There is no way around this.

1. Generate a new key, put the new public key in `key.rs`, update the secrets.
2. Release a new version as usual.
3. Tell users (README, landing page, a GitHub discussion) to download and install that version by hand once. It installs over the old one and keeps their pages. After that, updates work again.
