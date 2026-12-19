import png2icons from "png2icons";
import { renderIcon } from "./build-icons.mjs";
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { chmod, cp, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { packager } from "@electron/packager";
import manifest from "../package.json" with { type: "json" };

const guiDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(guiDir, "../..");
const backendName = process.platform === "win32" ? "autonomics.exe" : "autonomics";

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { stdio: "inherit", ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error(`${command} ${args.join(" ")} exited with ${result.status ?? result.signal}`);
  }
  return result;
}

async function buildBackend() {
  // The gateway embeds the GUI bundle via include_str!/include_bytes!,
  // so build and sync it before compiling the Rust binary.
  run(process.platform === "win32" ? "npm.cmd" : "npm", ["run", "build:gateway"], { cwd: guiDir });

  const result = spawnSync(
    process.env.CARGO || "cargo",
    ["build", "--release", "--locked", "-p", "autonomics", "--message-format=json"],
    {
      cwd: repoRoot,
      stdio: ["ignore", "pipe", "inherit"],
      encoding: "utf8",
      maxBuffer: 256 * 1024 * 1024,
    },
  );
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error(`cargo build -p autonomics exited with ${result.status ?? result.signal}`);
  }

  let executable = "";
  for (const line of result.stdout.split("\n")) {
    if (!line.trim()) continue;
    try {
      const message = JSON.parse(line);
      if (
        message.reason === "compiler-artifact" &&
        message.target?.name === "autonomics" &&
        message.target?.kind?.includes("bin") &&
        message.executable
      ) {
        executable = message.executable;
      }
    } catch {
      // Ignore non-JSON lines from cargo.
    }
  }
  if (!executable || !existsSync(executable)) {
    throw new Error("Could not locate the compiled autonomics backend executable.");
  }
  return executable;
}

const backend = process.env.AUTONOMICS_BACKEND_BINARY
  ? path.resolve(repoRoot, process.env.AUTONOMICS_BACKEND_BINARY)
  : await buildBackend();
if (!existsSync(backend)) {
  throw new Error(`Backend executable not found: ${backend}`);
}

const staging = await mkdtemp(path.join(tmpdir(), "autonomics-desktop-"));
const appStaging = path.join(staging, "app");
const resourceStaging = path.join(staging, "resources");
try {
  await mkdir(appStaging);
  await mkdir(resourceStaging);
  await cp(new URL("../electron/", import.meta.url), path.join(appStaging, "electron"), { recursive: true });
  const iconDir = path.join(appStaging, "public", "icons");
  await mkdir(iconDir, { recursive: true });
  await cp(new URL("../public/icons/autonomics-512.png", import.meta.url), path.join(iconDir, "autonomics-512.png"));
  let icon;
  if (process.platform === "darwin" || process.platform === "win32") {
    const mac = process.platform === "darwin";
    icon = path.join(staging, mac ? "autonomics.icns" : "autonomics.ico");
    const bytes = mac
      ? png2icons.createICNS(renderIcon(1024), png2icons.BICUBIC, 0)
      : png2icons.createICO(renderIcon(256), png2icons.BICUBIC, 0, true, true);
    if (!bytes) throw new Error("Unable to encode desktop icon");
    await writeFile(icon, bytes);
  }
  const stagedBackend = path.join(resourceStaging, backendName);
  await cp(backend, stagedBackend);
  if (process.platform !== "win32") await chmod(stagedBackend, 0o755);
  await writeFile(path.join(appStaging, "package.json"), JSON.stringify({
    name: "autonomics-desktop",
    version: manifest.version,
    main: manifest.main,
  }));
  const bundles = await packager({
    dir: appStaging,
    icon,
    name: "Autonomics",
    electronVersion: manifest.devDependencies.electron,
    asar: true,
    extraResource: [stagedBackend],
    out: process.argv[2] ?? "desktop-dist",
    overwrite: true,
    appBundleId: "org.autonomics.desktop",
  });
  console.log(bundles.join("\n"));
} finally {
  await rm(staging, { recursive: true, force: true });
}
