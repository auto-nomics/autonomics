import path from "node:path";
import { build } from "esbuild";
import type { Plugin } from "vite";

export async function bundleWikiDemoRuntime(gui: string) {
  const runner = path.join(gui, "scripts/wiki-demo-runner.tsx");
  const { outputFiles } = await build({
    entryPoints: [runner],
    outfile: path.join(gui, "wiki-demo-runtime.js"),
    alias: Object.fromEntries(["react", "react-dom", "d3", "animejs"].map(name =>
      [name, path.join(gui, "node_modules", name)])),
    define: { "process.env.NODE_ENV": '"production"' },
    jsx: "automatic",
    target: "es2022",
    format: "iife",
    bundle: true,
    write: false,
    minify: true,
  });
  return {
    script: outputFiles.find(file => file.path.endsWith(".js"))!.text,
    style: outputFiles.find(file => file.path.endsWith(".css"))!.text,
  };
}

/** Bundle the trusted runner separately so the iframe has its own React instance. */
export function wikiDemoRuntime(gui: string): Plugin {
  const id = "\0virtual:wiki-demo-runtime";
  const runner = path.join(gui, "scripts/wiki-demo-runner.tsx");
  const framework = path.resolve(gui, "../agent-demo/src");
  let bundle: Promise<string> | undefined;

  return {
    name: "wiki-demo-runtime",
    resolveId(source) { if (source === "virtual:wiki-demo-runtime") return id; },
    load(source) {
      if (source !== id) return;
      this.addWatchFile(runner);
      for (const name of ["index.ts", "use-demo.ts", "demo-interaction.ts", "controls.tsx", "visuals.tsx", "styles.css"]) {
        this.addWatchFile(path.join(framework, name));
      }
      bundle ??= bundleWikiDemoRuntime(gui).then(({ script, style }) =>
        `export const script = ${JSON.stringify(script)}; export const style = ${JSON.stringify(style)};`
      ).catch(error => { bundle = undefined; throw error; });
      return bundle;
    },
    watchChange(file) {
      if (file === runner || file.startsWith(framework + path.sep)) bundle = undefined;
    },
  };
}
