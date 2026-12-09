# Brand

## Name check (2026-12-09)

A quick search, not legal advice. Before the public launch, run a proper search in the official registers (USPTO, EUIPO, UK IPO) or ask a trademark attorney.

- **USPTO:** one record for NART (serial 76160687, filed 2000 by a company in Paris, classes 9, 16, 35, 36, 38, 41, 42). It's listed as dead. No live NART software mark found. Sources: [Markinton](https://markinton.com/trademark/nart-76160687), [TrademarkDir](https://trademarkdir.com/owner/nart).
- **App Store:** [N-ART](https://apps.apple.com/us/app/nart/id1428783781), a free iOS app for sharing paintings with artists and galleries (Entertainment). Different field, different spelling.
- **Web and GitHub:** no AI or desktop app called Nart. Nearby names (NexArt, Dart AI, NAT AI, Art AI) are spelled differently.
- **Not checked:** EUIPO and UK IPO directly, and the Microsoft Store.

Verdict: no blocking collision found. The owner confirms the name.

## Logo

Option C, "Margin n": a lowercase n whose stem is the ink-margin meter from the app, partly filled. It's on a sage tile.

| File                                      | Use                                                             |
| ----------------------------------------- | --------------------------------------------------------------- |
| `brand/logo.svg`                          | The mark, 512 box. Source for `pnpm tauri icon` and the favicon |
| `brand/logo-16.svg`                       | Hand-set for 16 px (the 16 px frame of `icon.ico`)              |
| `brand/wordmark.svg`, `wordmark-dark.svg` | Mark and name, for light and dark backgrounds                   |
| `brand/social-preview.svg` / `.png`       | 1280×640 GitHub social preview                                  |

Colors: tile `#3f6b3b` (accent), arch `#f3f4ee` (light ground), track `#2f5230`, fill `#c5d8b9`. The text in the SVGs is outlined from Hanken Grotesk (OFL), so the files need no fonts.

To rebuild: run `brand/build.mjs` (needs `fontkit`), then `pnpm tauri icon brand/logo.svg`, delete the generated `android/`, `ios/` and `64x64.png`, then run `brand/ico.mjs` (needs `@resvg/resvg-js`).
