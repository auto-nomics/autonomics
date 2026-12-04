import * as React from "react";
import * as jsx from "react/jsx-runtime";
import * as dom from "react-dom/client";
import * as d3 from "d3";
import * as anime from "animejs";
import * as framework from "../../agent-demo/src/index";

const imports = new Map<string, unknown>([
  ["react", React], ["react/jsx-runtime", jsx], ["react-dom/client", dom],
  ["d3", d3], ["animejs", anime], ["@autonomics/agent-demo", framework],
]);
type Module = { exports: { default?: React.ComponentType } };
type Factory = (require: (name: string) => unknown, module: Module, exports: Module["exports"]) => void;
type Register = NonNullable<React.ContextType<typeof framework.DemoPlaybackContext>>;
const registered = new Set<Parameters<Register>[0]>();
const send = (type: string, payload?: unknown) => parent.postMessage({ channel: "wiki-demo", type, payload }, "*");
const report = (cause: unknown) => send("error", String(cause));
const reportControls = () => send("controls", [...registered][0]?.current.steps.map(step => step.title) ?? null);
const register: Register = control => {
  registered.add(control);
  reportControls();
  return () => { registered.delete(control); reportControls(); };
};

addEventListener("error", event => report(event.error ?? event.message));
addEventListener("unhandledrejection", event => report(event.reason));
addEventListener("message", event => {
  if (event.source !== parent || event.data?.channel !== "wiki-demo-control") return;
  const control = [...registered][0]?.current;
  if (!control) return;
  const { action, step } = event.data;
  if (action === "play" || action === "pause" || action === "reset") control[action]();
  if (action === "step" && Number.isInteger(step) && step >= 0 && step < control.steps.length) control.goToStep(step);
});

Object.assign(window, {
  runWikiDemo(factory: Factory) {
    try {
      const module: Module = { exports: {} };
      factory(name => {
        if (!imports.has(name)) throw new Error(`Unsupported demo import: ${name}`);
        return imports.get(name);
      }, module, module.exports);
      const Component = module.exports.default;
      if (!Component) throw new Error("Export a React component as the module default.");
      const root = dom.createRoot(document.getElementById("demo-root")!, { onUncaughtError: report });
      root.render(<framework.DemoPlaybackContext.Provider value={register}><Component /></framework.DemoPlaybackContext.Provider>);
      send("ready");
    } catch (error) {
      report(error);
    }
  },
});
