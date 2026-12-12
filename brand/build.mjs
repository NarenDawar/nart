// Builds the outlined brand SVGs (logo, 16 px logo, wordmarks, social preview) from the app fonts.
// Needs `fontkit` installed: node brand/build.mjs. Paths are relative to this file.
import * as fontkit from "fontkit";
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
const FONTS = fileURLToPath(new URL("../src/design/fonts/", import.meta.url));
const OUT = fileURLToPath(new URL("./", import.meta.url));
function text(font, str, size, tracking = 0) {
  const f = fontkit.openSync(FONTS + font); const run = f.layout(str); const s = size / f.unitsPerEm;
  let x = 0; const parts = [];
  run.glyphs.forEach((g, i) => { parts.push(g.path.scale(s, -s).translate(x, 0).toSVG()); x += run.positions[i].xAdvance * s + tracking; });
  return { d: parts.join(""), w: x - tracking, cap: f.capHeight * s };
}
// The mark, in a 512 box. Exported as a group so other files can place it.
const markBody = `<rect width="512" height="512" rx="112" fill="#3f6b3b"/><path d="M178 250c6-62 50-98 106-98 58 0 90 38 90 102v126" fill="none" stroke="#f3f4ee" stroke-width="72" stroke-linecap="round"/><rect x="140" y="132" width="76" height="248" rx="38" fill="#2f5230"/><rect x="140" y="224" width="76" height="156" rx="38" fill="#c5d8b9"/>`;
const svg = (w, h, body, title) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${w} ${h}" width="${w}" height="${h}" role="img" aria-label="${title}"><title>${title}</title>${body}</svg>\n`;
writeFileSync(OUT + "logo.svg", svg(512, 512, markBody, "Nart"));
// Hand-set for 16 px: whole pixels, thicker strokes, no dark track (it vanishes at this size).
writeFileSync(OUT + "logo-16.svg", svg(16, 16, `<rect width="16" height="16" rx="3.5" fill="#3f6b3b"/><path d="M6 8.2c0.3-2 1.7-3.2 3.4-3.2 1.9 0 2.6 1.2 2.6 3.2V12" fill="none" stroke="#f3f4ee" stroke-width="2.4" stroke-linecap="round"/><rect x="3.8" y="4" width="2.6" height="8.2" rx="1.3" fill="#2f5230"/><rect x="3.8" y="7" width="2.6" height="5.2" rx="1.3" fill="#c5d8b9"/>`, "Nart"));
// Wordmark: mark + "Nart" in Hanken Grotesk 600, outlined.
for (const [name, ink] of [["wordmark.svg", "#1e2520"], ["wordmark-dark.svg", "#e3e6dd"]]) {
  const t = text("HankenGrotesk-600.woff2", "Nart", 200, -4);
  const markSize = 200, gap = 48, h = 200;
  const ty = h / 2 + t.cap / 2;
  writeFileSync(OUT + name, svg(Math.ceil(markSize + gap + t.w), h,
    `<g transform="scale(${markSize / 512})">${markBody}</g><path transform="translate(${markSize + gap} ${ty})" fill="${ink}" d="${t.d}"/>`, "Nart"));
}
// Social preview, 1280x640, on the light ground.
{
  const name = text("HankenGrotesk-600.woff2", "Nart", 168, -4);
  const line1 = text("HankenGrotesk-400.woff2", "A notebook for an AI model", 52);
  const line2 = text("HankenGrotesk-400.woff2", "that runs on your own computer.", 52);
  const mark = 220, x0 = 136, mx = x0, my = 120;
  const body = `<rect width="1280" height="640" fill="#f3f4ee"/>` +
    `<g transform="translate(${mx} ${my}) scale(${mark / 512})">${markBody}</g>` +
    `<path transform="translate(${mx + mark + 48} ${my + mark / 2 + name.cap / 2})" fill="#1e2520" d="${name.d}"/>` +
    `<path transform="translate(${x0} 468)" fill="#56614f" d="${line1.d}"/>` +
    `<path transform="translate(${x0} 536)" fill="#56614f" d="${line2.d}"/>`;
  writeFileSync(OUT + "social-preview.svg", svg(1280, 640, body, "Nart: a notebook for an AI model that runs on your own computer"));
}
console.log("ok");
