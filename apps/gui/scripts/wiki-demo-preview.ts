import { buildDemoDocument, controlChannel, sandboxChannel } from "../src/features/wiki/demo-sandbox";

type Action = { name: string; input?: unknown };

type PreviewState = {
  status: "loading" | "ready" | "error";
  error?: string;
  height?: number;
  consoleErrors: string[];
  interaction?: unknown;
};

Object.assign(window, {
  async startWikiDemoPreview(source: string, delayMs: number, state: PreviewState, actions: Action[] = []) {
    try {
      const html = await buildDemoDocument(source);
      const frame = document.createElement("iframe");
      frame.title = "Demo preview";
      frame.sandbox.add("allow-scripts");
      frame.style.cssText = "display:block;width:100%;height:100vh;border:0;background:transparent;color-scheme:dark";
      let ready = false;
      let captureScheduled = false;
      let nextAction = 0;
      let requestId = 0;
      let pending: "read" | "dispatch" | undefined;
      const request = (method: "read" | "dispatch", action?: Action) => {
        pending = method;
        frame.contentWindow?.postMessage({ channel: controlChannel, request: {
          id: ++requestId, method, name: action?.name, input: action?.input,
        } }, "*");
      };
      const advance = () => {
        if (state.status !== "loading") return;
        if (nextAction < actions.length) {
          request("dispatch", actions[nextAction++]);
          return;
        }
        requestAnimationFrame(() => requestAnimationFrame(() => {
          setTimeout(() => {
            if (state.status === "loading") request("read");
          }, delayMs);
        }));
      };
      window.addEventListener("message", event => {
        if (event.source !== frame.contentWindow || event.data?.channel !== sandboxChannel) return;
        const { type, payload } = event.data;
        if (type === "error" && typeof payload === "string") {
          state.error = payload.slice(0, 1000);
          state.status = "error";
        }
        if (type === "console-error" && typeof payload === "string" && state.consoleErrors.length < 8) {
          state.consoleErrors.push(payload.slice(0, 1000));
        }
        if (type === "resize" && typeof payload === "number" && Number.isFinite(payload) && payload > 0) {
          state.height = payload;
          frame.style.height = `${Math.min(window.innerHeight, Math.max(160, payload))}px`;
        }
        if (type === "interaction" && pending && payload?.id === requestId && state.status === "loading") {
          const method = pending;
          pending = undefined;
          if (typeof payload.error === "string") {
            state.error = payload.error.slice(0, 1000);
            state.status = "error";
          } else if (method === "dispatch") {
            advance();
          } else if (typeof payload.data === "string" && payload.data.length <= 16_384) {
            try {
              state.interaction = JSON.parse(payload.data);
              state.status = "ready";
            } catch {
              state.error = "Invalid demo interaction snapshot.";
              state.status = "error";
            }
          } else {
            state.error = "Invalid demo interaction snapshot.";
            state.status = "error";
          }
        }
        if (type === "ready") ready = true;
        if (ready && state.height && !captureScheduled && state.status === "loading") {
          captureScheduled = true;
          advance();
        }
      });
      frame.srcdoc = html;
      document.body.append(frame);
    } catch (error) {
      state.error = String(error).slice(0, 1000);
      state.status = "error";
    }
  },
});
