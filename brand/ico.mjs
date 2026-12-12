// Packs src-tauri/icons/icon.ico (16 px from the hand-set logo-16.svg) and renders social-preview.png.
// Run after `pnpm tauri icon brand/logo.svg`, from a scratch folder with `@resvg/resvg-js` installed.
// Packs icon.ico from PNG renders: 16 px from the hand-set logo-16.svg, the rest from logo.svg.
import { Resvg } from "@resvg/resvg-js";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
// Paths are relative to this file.
const B = fileURLToPath(new URL("./", import.meta.url));
const ICO = fileURLToPath(new URL("../src-tauri/icons/icon.ico", import.meta.url));
const render = (file, size) => new Resvg(readFileSync(B + file), { fitTo: { mode: "width", value: size } }).render().asPng();
const sizes = [16, 24, 32, 48, 64, 256];
const pngs = sizes.map((s) => render(s === 16 ? "logo-16.svg" : "logo.svg", s));
const head = Buffer.alloc(6); head.writeUInt16LE(0, 0); head.writeUInt16LE(1, 2); head.writeUInt16LE(sizes.length, 4);
let offset = 6 + 16 * sizes.length; const dir = [];
sizes.forEach((s, i) => {
  const e = Buffer.alloc(16);
  e.writeUInt8(s === 256 ? 0 : s, 0); e.writeUInt8(s === 256 ? 0 : s, 1); e.writeUInt8(0, 2); e.writeUInt8(0, 3);
  e.writeUInt16LE(1, 4); e.writeUInt16LE(32, 6); e.writeUInt32LE(pngs[i].length, 8); e.writeUInt32LE(offset, 12);
  offset += pngs[i].length; dir.push(e);
});
writeFileSync(ICO, Buffer.concat([head, ...dir, ...pngs]));
writeFileSync(B + "social-preview.png", new Resvg(readFileSync(B + "social-preview.svg"), { fitTo: { mode: "width", value: 1280 } }).render().asPng());
console.log("ok");
