import * as React from "react";
import * as jsx from "react/jsx-runtime";
import * as dom from "react-dom/client";
import { flushSync } from "react-dom";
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

type RegisterInteraction = NonNullable<React.ContextType<typeof framework.DemoInteractionContext>>;
const interactions = new Set<Parameters<RegisterInteraction>[0]>();
const registerInteraction: RegisterInteraction = interaction => {
  interactions.add(interaction);
  return () => { interactions.delete(interaction); };
};

function handleInteraction(request: { id: number; method: "read" | "dispatch"; name?: string; input?: framework.DemoJson }) {
  const { id, method, name, input } = request;
  if (!Number.isSafeInteger(id) || (method !== "read" && method !== "dispatch")) return;
  try {
    if (interactions.size > 1) throw new Error("Expose one interaction model per demo.");
    const interaction = interactions.values().next().value;
    if (method === "dispatch") {
      const actions = interaction?.current.actions;
      if (!actions || typeof name !== "string" || !Object.hasOwn(actions, name)) {
        throw new Error(`Unknown demo action: ${String(name)}`);
      }
      flushSync(() => actions[name].run(input ?? null));
      send("interaction", { id });
      return;
    }
    const snapshot = interaction ? {
      ...interaction.current.snapshot,
      actions: Object.entries(interaction.current.actions).map(([name, action]) => ({
        name, description: action.description,
      })),
    } : null;
    const data = JSON.stringify(snapshot);
    if (data.length > 16_384) throw new Error("Demo interaction snapshot exceeds 16,384 characters.");
    send("interaction", { id, data });
  } catch (error) {
    send("interaction", { id, error: String(error).slice(0, 1000) });
  }
}

function Ready({ children }: { children: React.ReactNode }) {
  React.useLayoutEffect(() => send("ready"), []);
  return children;
}

addEventListener("error", event => report(event.error ?? event.message));
addEventListener("unhandledrejection", event => report(event.reason));
addEventListener("message", event => {
  if (event.source !== parent || event.data?.channel !== "wiki-demo-control") return;
  if (event.data.request) {
    handleInteraction(event.data.request);
    return;
  }
  const control = [...registered][0]?.current;
  if (!control) return;
  const { action, step } = event.data as { action?: unknown; step?: unknown };
  if (action === "play" || action === "pause" || action === "reset") control[action]();
  if (action === "step" && typeof step === "number" && Number.isInteger(step) &&
      step >= 0 && step < control.steps.length) control.goToStep(step);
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
      root.render(
        <framework.DemoPlaybackContext.Provider value={register}>
          <framework.DemoInteractionContext.Provider value={registerInteraction}>
            <Ready><Component /></Ready>
          </framework.DemoInteractionContext.Provider>
        </framework.DemoPlaybackContext.Provider>,
      );
    } catch (error) {
      report(error);
    }
  },
});
