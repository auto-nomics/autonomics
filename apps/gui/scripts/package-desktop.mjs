import { mkdtemp, cp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { packager } from "@electron/packager";
import manifest from "../package.json" with { type: "json" };

const staging = await mkdtemp(join(tmpdir(), "autonomics-desktop-"));
try {
  await cp(new URL("../electron/", import.meta.url), join(staging, "electron"), { recursive: true });
  await writeFile(join(staging, "package.json"), JSON.stringify({
    name: "autonomics-desktop",
    version: manifest.version,
    main: manifest.main,
  }));
  const bundles = await packager({
    dir: staging,
    name: "Autonomics",
    electronVersion: manifest.devDependencies.electron,
    asar: true,
    out: process.argv[2] ?? "desktop-dist",
    overwrite: true,
    appBundleId: "org.autonomics.desktop",
  });
  console.log(bundles.join("\n"));
} finally {
  await rm(staging, { recursive: true, force: true });
}
