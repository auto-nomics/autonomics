// Copies the fonts Excalidraw fetches at runtime next to the GUI, so the
// editor never asks a CDN for them (`window.EXCALIDRAW_ASSET_PATH = "/excalidraw/"`).
// CJK text pulls only the unicode-range subsets it shows, not all of Xiaolai.
import { cp, mkdir, rm, stat } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const gui = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const source = path.join(gui, "node_modules", "@excalidraw", "excalidraw", "dist", "prod", "fonts");
const target = path.join(gui, "public", "excalidraw", "fonts");

await stat(source); // fail loudly when dependencies are not installed
await rm(target, { recursive: true, force: true });
await mkdir(target, { recursive: true });
await cp(source, target, { recursive: true });
console.log(`Synced Excalidraw fonts to ${path.relative(process.cwd(), target)}`);
