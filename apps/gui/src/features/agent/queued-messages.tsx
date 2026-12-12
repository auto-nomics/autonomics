import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, ChevronUp, Copy, Loader2, MessageSquare } from "lucide-react";
import { toast } from "sonner";
import { parseContextMessage } from "@/features/context/context-model";
import type { QueuedMessage } from "@/types";

/**
 * The messages sent to the agent that it has not picked up yet, laid out the
 * way Orca lays out its queue: a low card above the composer, one header row
 * that names the state and folds the list, and one single-line row per
 * message whose action appears when the row is hovered.
 */
export function QueuedMessages({ messages }: { messages: QueuedMessage[] }) {
  const { t } = useTranslation("agent");
  const listId = useId();
  // Open while there is something to show; the header folds it to a count.
  const [folded, setFolded] = useState(false);
  useEffect(() => {
    if (!messages.length) setFolded(false);
  }, [messages.length]);
  if (!messages.length) return null;

  return (
    <div data-agent-queue="" className="relative shrink-0 px-3 pt-2 sm:px-4">
      <section
        aria-label={t("queued.ariaLabel")}
        className="mx-auto w-full rounded-lg border border-border bg-muted/50 text-xs text-muted-foreground shadow-xs"
      >
        <div className="flex h-8 items-center gap-1 px-1.5">
          <button
            type="button"
            aria-expanded={!folded}
            aria-controls={listId}
            aria-label={t("queued.toggle")}
            onClick={() => setFolded(open => !open)}
            className="group/queue-header flex h-6 min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md px-1.5 text-left outline-none hover:bg-accent hover:text-accent-foreground focus-visible:ring-2 focus-visible:ring-ring"
          >
            <span className="min-w-0 truncate">
              <span className="font-medium text-foreground group-hover/queue-header:text-accent-foreground">
                {folded ? t("queued.queuedCount", { count: messages.length }) : t("queued.queued")}
              </span>
            </span>
            {folded
              ? <ChevronDown className="size-3 shrink-0" aria-hidden="true" />
              : <ChevronUp className="size-3 shrink-0" aria-hidden="true" />}
          </button>
        </div>
        <ol
          id={listId}
          hidden={folded}
          className="max-h-40 overflow-y-auto px-1.5 pb-1.5"
        >
          {messages.map(item => <QueuedRow key={item.id} message={item} />)}
        </ol>
      </section>
    </div>
  );
}

function QueuedRow({ message }: { message: QueuedMessage }) {
  const { t } = useTranslation("agent");
  const parsed = parseContextMessage(message.text);
  const text = parsed?.text ?? message.text;
  const sending = message.status === "sending";
  const detail = [
    sending ? t("queued.sending") : t("queued.queuedWaiting"),
    ...(parsed?.resources.length ? [t("queued.attachedRefs", { count: parsed.resources.length })] : []),
  ].join(" · ");

  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      toast.success(t("queued.copied"));
    } catch {
      toast.error(t("queued.copyFailed"));
    }
  }

  return (
    <li
      data-queued-message-id={message.id}
      data-queued-message-state={message.status}
      className="group/queued relative rounded-md px-2.5 py-1.5 outline-none hover:bg-foreground/5 focus-within:bg-foreground/5"
    >
      <div className="flex min-w-0 items-center gap-1.5 pr-7">
        {sending
          ? <Loader2 className="size-3.5 shrink-0 animate-spin text-muted-foreground" aria-hidden="true" />
          : <MessageSquare className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />}
        <div className="min-w-0 flex-1">
          <p className="truncate text-sm text-foreground" title={text}>{text}</p>
          <p className="truncate text-xs text-muted-foreground">{detail}</p>
        </div>
      </div>
      {/* The row's action stays out of sight until the row is hovered or focused. */}
      <div className="pointer-events-none absolute inset-y-0 right-1 flex items-center opacity-0 transition-opacity group-hover/queued:pointer-events-auto group-hover/queued:opacity-100 group-focus-within/queued:pointer-events-auto group-focus-within/queued:opacity-100">
        <button
          type="button"
          aria-label={t("queued.copy")}
          title={t("queued.copy")}
          onClick={() => void copy()}
          className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-accent-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
        >
          <Copy className="size-3" aria-hidden="true" />
        </button>
      </div>
    </li>
  );
}
