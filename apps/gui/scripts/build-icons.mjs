import { readFile, writeFile } from "node:fs/promises";
import { Resvg } from "@resvg/resvg-js";

const icons = new URL("../public/icons/", import.meta.url);
const svg = await readFile(new URL("autonomics.svg", icons));

export function renderIcon(value) {
  return new Resvg(svg, { fitTo: { mode: "width", value } }).render().asPng();
}

for (const size of [180, 192, 512]) {
  await writeFile(new URL(`autonomics-${size}.png`, icons), renderIcon(size));
}
