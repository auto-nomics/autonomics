import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Maximize2, Minimize2, Play, RotateCcw, Square } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useContextBasket } from "@/features/context";
import { clearDemoDiagnostic, recordDemoDiagnostic } from "./demo-diagnostics";
import { buildDemoDocument, controlChannel, sandboxChannel } from "./demo-sandbox";

export function DemoPlayer({ title, loadSource, actions, autoRun = true, entryId, attachmentId }: {
  title: string;
  loadSource: () => Promise<string>;
  actions?: ReactNode;
  autoRun?: boolean;
  entryId?: string;
  attachmentId?: string;
}) {
  const { t } = useTranslation("wiki");
  const basket = useContextBasket();
  const container = useRef<HTMLElement>(null);
  const iframe = useRef<HTMLIFrameElement>(null);
  const generation = useRef(0);
  const [document, setDocument] = useState<{ id: number; html: string }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [consoleErrors, setConsoleErrors] = useState<string[]>([]);
  const [steps, setSteps] = useState<string[] | null>(null);
  const [fullscreen, setFullscreen] = useState(false);
  const [stepChoice, setStepChoice] = useState("");
  const stepTrigger = useRef<HTMLButtonElement>(null);
  const [frameHeight, setFrameHeight] = useState(320);

  useEffect(() => {
    const message = (event: MessageEvent) => {
      if (event.source !== iframe.current?.contentWindow || event.data?.channel !== sandboxChannel) return;
      const { type, payload } = event.data;
      if (type === "ready") setBusy(false);
      if (type === "resize" && typeof payload === "number" && Number.isFinite(payload)) {
        setFrameHeight(Math.max(160, Math.min(2400, Math.ceil(payload))));
      }
      if (type === "error" && typeof payload === "string") {
        setBusy(false);
        setError(payload.slice(0, 1000));
      }
      if (type === "console-error" && typeof payload === "string") {
        const text = payload.slice(0, 1000);
        setConsoleErrors((prev) => (prev.includes(text) ? prev : [...prev.slice(-9), text]));
      }
      if (type === "controls") {
        setSteps(Array.isArray(payload) ? payload.slice(0, 40).map(step => typeof step === "string" ? step.slice(0, 120) : "") : null);
      }
      if (type === "keydown" && payload && typeof payload === "object") {
        const data = payload as Record<string, unknown>;
        const key = typeof data.key === "string" ? data.key : "";
        const code = typeof data.code === "string" ? data.code : "";
        if ((key || code) && container.current) {
          container.current.dispatchEvent(
            new KeyboardEvent("keydown", {
              key,
              code,
              ctrlKey: Boolean(data.ctrlKey),
              metaKey: Boolean(data.metaKey),
              shiftKey: Boolean(data.shiftKey),
              altKey: Boolean(data.altKey),
              repeat: Boolean(data.repeat),
              bubbles: true,
              cancelable: true,
            }),
          );
        }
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

  useEffect(() => {
    if (!entryId || !attachmentId) return;
    recordDemoDiagnostic({
      entryId,
      attachmentId,
      title,
      status: error ? "error" : busy ? "loading" : "ready",
      error: error || null,
      consoleErrors,
      height: document ? frameHeight : null,
      updatedAt: Date.now(),
    });
  }, [entryId, attachmentId, title, error, busy, consoleErrors, document, frameHeight]);

  useEffect(() => {
    if (!entryId || !attachmentId) return;
    return () => clearDemoDiagnostic(entryId, attachmentId);
  }, [entryId, attachmentId]);

  useEffect(() => {
    if (autoRun) void run();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [autoRun]);

  function stop() {
    generation.current += 1;
    setDocument(undefined);
    setBusy(false);
    setError("");
    setConsoleErrors([]);
    setSteps(null);
    if (window.document.fullscreenElement === container.current) void window.document.exitFullscreen().catch(() => {});
  }

  async function run() {
    const id = ++generation.current;
    setDocument(undefined);
    setSteps(null);
    setBusy(true);
    setError("");
    setConsoleErrors([]);
    try {
      const html = await buildDemoDocument(await loadSource());
      if (id === generation.current) setDocument({ id, html });
    } catch (cause) {
      if (id !== generation.current) return;
      setBusy(false);
      setError(String(cause));
    }
  }

  function sendDebugToAgent() {
    if (!basket?.available) {
      toast.error("请先打开或选择一个 Agent 会话");
      return;
    }
    const payload = [
      `Wiki Demo 调试反馈：${title}`,
      entryId ? `entry_id: ${entryId}` : null,
      attachmentId ? `attachment_id: ${attachmentId}` : null,
      error ? `错误：\n${error}` : null,
      consoleErrors.length ? `控制台错误：\n${consoleErrors.join("\n")}` : null,
    ].filter(Boolean).join("\n\n");
    basket.add({
      kind: "evidence",
      id: `wiki-demo-debug:${entryId ?? ""}:${attachmentId ?? title}:${Date.now()}`,
      title: `Demo 调试 · ${title}`,
      scope: "Wiki Demo 运行诊断反馈",
      source: entryId && attachmentId ? `wiki-demo://${entryId}/${attachmentId}` : title,
      location: entryId ? { uri: `wiki:${entryId}`, entryId, attachmentId } : undefined,
      content: payload,
    });
    toast.success("已将演示报错加入中转站");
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
    // Only the header is a card. The demo itself has no border and no
    // background of its own, so it sits on the page like the text around it.
    <section ref={container} aria-label={title} className="wiki-demo-player overflow-hidden rounded-lg">
      <div className="rounded-lg border bg-card">
      <div className="flex flex-wrap items-center justify-between gap-2 px-3 py-2">
        <span className="min-w-0 break-words font-medium">{title}</span>
        <div className="flex flex-wrap items-center gap-1">
          {document || busy ? <>
            {/* Icons only; the name on each button is what a tooltip shows and a screen reader says. */}
            <Button size="icon-xs" variant="ghost" aria-label={t("demo.restart")} title={t("demo.restart")} onClick={() => void run()}><RotateCcw /></Button>
            <Button size="icon-xs" variant="ghost" aria-label={t("demo.stop")} title={t("demo.stop")} onClick={stop}><Square /></Button>
            {document && <Button size="icon-xs" variant="ghost" aria-label={fullscreen ? t("demo.exitFullscreen") : t("demo.fullscreen")}
              title={fullscreen ? t("demo.exitFullscreen") : t("demo.fullscreen")} onClick={() => void toggleFullscreen()}>
              {fullscreen ? <Minimize2 /> : <Maximize2 />}
            </Button>}
          </> : <Button size="icon-sm" aria-label={t("demo.run")} title={t("demo.run")} onClick={() => void run()}><Play /></Button>}
          {actions}
        </div>
      </div>
      {steps && (
          <div className="flex flex-wrap items-center gap-1 border-t px-3 py-1.5">
          {steps.length > 1 && <Button size="xs" variant="outline" onClick={() => control("play")}>{t("demo.play")}</Button>}
          <Button size="xs" variant="outline" onClick={() => control("pause")}>{t("demo.pause")}</Button>
          <Button size="xs" variant="outline" onClick={() => control("reset")}>{t("demo.reset")}</Button>
          {!!steps.length && <Select
            items={[{ value: "", label: t("demo.steps") }, ...steps.map((step, index) => ({ value: String(index), label: step || index + 1 }))]}
            value={stepChoice}
            onValueChange={value => {
              if (value === "" || value === null) return;
              control("step", Number(value));
              setStepChoice("");
              requestAnimationFrame(() => stepTrigger.current?.blur());
            }}>
            <SelectTrigger ref={stepTrigger} size="sm" className="px-2 text-xs" aria-label={t("demo.steps")}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {steps.map((step, index) => <SelectItem key={index} value={String(index)}>{step || index + 1}</SelectItem>)}
            </SelectContent>
          </Select>}
        </div>
      )}
      </div>
      {busy && <p role="status" className="px-3 py-2 text-xs text-muted-foreground">{t("demo.loading")}</p>}
      {(error || consoleErrors.length > 0) && (
        <div role="alert" className="flex items-start justify-between gap-2 bg-destructive/5 px-3 py-2 text-xs text-destructive">
          <div className="min-w-0 flex-1 space-y-1">
            {error && <p className="whitespace-pre-wrap break-words">{error}</p>}
            {consoleErrors.length > 0 && (
              <p className="whitespace-pre-wrap break-words font-mono text-[11px] opacity-90">
                {consoleErrors.join("\n")}
              </p>
            )}
          </div>
          {basket?.available && (
            <Button size="xs" variant="outline" className="shrink-0" onClick={sendDebugToAgent}>
              发送到 Agent 调试
            </Button>
          )}
        </div>
      )}
      {/* Match the sandboxed document's color-scheme so browsers keep the iframe transparent in both light and dark host themes. */}
      {document && <iframe key={document.id} ref={iframe} sandbox="allow-scripts" title={title} srcDoc={document.html}
        style={fullscreen ? { colorScheme: "dark" } : { height: `${frameHeight}px`, colorScheme: "dark" }}
        className={fullscreen ? "block min-h-0 w-full flex-1 bg-transparent" : "block w-full bg-transparent transition-[height] duration-150"} />}
    </section>
  );
}
