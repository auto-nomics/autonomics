import { Rss } from "lucide-react";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { gatewayRequest } from "@/gateway";
import { cn } from "@/lib/utils";

interface SchedulerStatus {
  running: boolean;
  active_checks: number;
  last_error: string | null;
}

export function RssSyncStatus() {
  const { t } = useTranslation("discovery");
  const [scheduler, setScheduler] = useState<SchedulerStatus | null>(null);

  useEffect(() => {
    const abort = new AbortController();
    let timer: ReturnType<typeof setTimeout>;

    async function poll() {
      let status: SchedulerStatus | null = null;
      try {
        const data = await gatewayRequest("GET", "/bib/rss/status", undefined, {
          signal: abort.signal,
        });
        status = data.scheduler ?? null;
      } catch {
        // Retry on the next poll if the gateway is unavailable.
      }
      if (abort.signal.aborted) return;
      setScheduler(status);
      timer = setTimeout(poll, 5000);
    }

    void poll();
    return () => {
      abort.abort();
      clearTimeout(timer);
    };
  }, []);

  let label = t("rss.connecting");
  if (scheduler) {
    if (!scheduler.running) label = t("rss.syncStopped");
    else if (scheduler.active_checks) label = t("rss.checksActive", { count: scheduler.active_checks });
    else label = t("rss.syncOn");
  }

  const text = `RSS · ${label}`;
  const error = scheduler?.last_error
    ? t("rss.backgroundServiceError", { error: scheduler.last_error })
    : null;

  return (
    <span
      role="status"
      title={error ? `${text} — ${error}` : text}
      className={cn(
        "inline-flex shrink-0 items-center text-muted-foreground",
        scheduler?.running && "text-primary",
        error && "text-destructive",
      )}
    >
      <Rss aria-hidden className={cn("size-3.5", scheduler?.running && scheduler.active_checks > 0 && "animate-pulse motion-reduce:animate-none")} />
      <span className="sr-only">{error ? `${text} — ${error}` : text}</span>
    </span>
  );
}
