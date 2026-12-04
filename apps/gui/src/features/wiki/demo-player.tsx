import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { buildDemoDocument, controlChannel, sandboxChannel } from "./demo-sandbox";

export function DemoPlayer({ title, loadSource, actions }: {
  title: string;
  loadSource: () => Promise<string>;
  actions?: ReactNode;
}) {
  const { t } = useTranslation("wiki");
  const container = useRef<HTMLElement>(null);
  const iframe = useRef<HTMLIFrameElement>(null);
  const generation = useRef(0);
  const [document, setDocument] = useState<{ id: number; html: string }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [steps, setSteps] = useState<string[] | null>(null);
  const [fullscreen, setFullscreen] = useState(false);

  useEffect(() => {
    const message = (event: MessageEvent) => {
      if (event.source !== iframe.current?.contentWindow || event.data?.channel !== sandboxChannel) return;
      const { type, payload } = event.data;
      if (type === "ready") setBusy(false);
      if (type === "error" && typeof payload === "string") {
        setBusy(false);
        setError(payload.slice(0, 1000));
      }
      if (type === "controls") {
        setSteps(Array.isArray(payload) ? payload.slice(0, 40).map(step => typeof step === "string" ? step.slice(0, 120) : "") : null);
      }
    };
    const fullscreenChange = () => setFullscreen(window.document.fullscreenElement === container.current);
    window.addEventListener("message", message);
    window.document.addEventListener("fullscreenchange", fullscreenChange);
    return () => {
      generation.current += 1;
      window.removeEventListener("message", message);
      window.document.removeEventListener("fullscreenchange", fullscreenChange);
    };
  }, []);

  function stop() {
    generation.current += 1;
    setDocument(undefined);
    setBusy(false);
    setError("");
    setSteps(null);
    if (window.document.fullscreenElement === container.current) void window.document.exitFullscreen().catch(() => {});
  }

  async function run() {
    const id = ++generation.current;
    setDocument(undefined);
    setSteps(null);
    setBusy(true);
    setError("");
    try {
      const html = await buildDemoDocument(await loadSource());
      if (id === generation.current) setDocument({ id, html });
    } catch (cause) {
      if (id !== generation.current) return;
      setBusy(false);
      setError(String(cause));
    }
  }

  function control(action: "play" | "pause" | "reset" | "step", step?: number) {
    iframe.current?.contentWindow?.postMessage({ channel: controlChannel, action, step }, "*");
  }

  async function toggleFullscreen() {
    try {
      if (fullscreen) await window.document.exitFullscreen();
      else await container.current?.requestFullscreen();
    } catch (cause) {
      setError(String(cause));
    }
  }

  return (
    <section ref={container} aria-label={title} className="wiki-demo-player space-y-2 rounded-lg border bg-card p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="min-w-0 break-words font-medium">{title}</span>
        <div className="flex flex-wrap items-center gap-1">
          {document || busy ? <>
            <Button size="xs" variant="ghost" onClick={() => void run()}>{t("demo.restart")}</Button>
            <Button size="xs" variant="ghost" onClick={stop}>{t("demo.stop")}</Button>
            {document && <Button size="xs" variant="ghost" onClick={() => void toggleFullscreen()}>
              {t(fullscreen ? "demo.exitFullscreen" : "demo.fullscreen")}
            </Button>}
          </> : <Button size="xs" onClick={() => void run()}>{t("demo.run")}</Button>}
          {actions}
        </div>
      </div>
      {steps && (
        <div className="flex flex-wrap items-center gap-1">
          {steps.length > 1 && <Button size="xs" variant="outline" onClick={() => control("play")}>{t("demo.play")}</Button>}
          <Button size="xs" variant="outline" onClick={() => control("pause")}>{t("demo.pause")}</Button>
          <Button size="xs" variant="outline" onClick={() => control("reset")}>{t("demo.reset")}</Button>
          {!!steps.length && <select className="rounded-md border bg-background px-2 py-1 text-xs" aria-label={t("demo.steps")} defaultValue=""
            onChange={event => {
              control("step", Number(event.currentTarget.value));
              event.currentTarget.value = "";
            }}>
            <option value="" disabled>{t("demo.steps")}</option>
            {steps.map((step, index) => <option key={index} value={index}>{step || index + 1}</option>)}
          </select>}
        </div>
      )}
      {busy && <p role="status" className="text-xs text-muted-foreground">{t("demo.loading")}</p>}
      {error && <p role="alert" className="whitespace-pre-wrap break-words text-xs text-destructive">{error}</p>}
      {document && <iframe key={document.id} ref={iframe} sandbox="allow-scripts" title={title} srcDoc={document.html}
        className="block h-[30rem] w-full rounded-md border bg-[#0b1620]" />}
    </section>
  );
}
