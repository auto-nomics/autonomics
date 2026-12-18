// The three dialogs the Git tab asks questions with: a form (new branch,
// tag, remote...), a searchable list (checkout, pull from, stash...) and a
// confirmation for what cannot be taken back. They stand in for VS Code's
// input box, quick pick and warning dialogs.
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { LoaderCircle, Search } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";

/** Text of a failed operation, as the dialog shows it above its buttons. */
export function gitErrorText(cause: unknown): string {
  const text = cause instanceof Error ? cause.message : String(cause);
  return text.length > 400 ? `${text.slice(0, 400)}…` : text;
}

function useDialogSubmit(open: boolean) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (open) setError(null);
  }, [open]);
  /** Resolves to whether `action` succeeded; the dialog stays open on failure. */
  const submit = async (action: () => Promise<unknown>): Promise<boolean> => {
    setBusy(true);
    try {
      await action();
      return true;
    } catch (cause) {
      setError(gitErrorText(cause));
      return false;
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, submit };
}

export type GitPromptField = {
  key: string;
  label: string;
  placeholder?: string;
  hint?: string;
  defaultValue?: string;
  multiline?: boolean;
  /** `true` hides the submit button until the value is not blank. */
  required?: boolean;
};

/** A small form. `onSubmit` receives the trimmed values; throwing keeps the
 * dialog open and shows the message. */
export function GitPromptDialog(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: string;
  fields: GitPromptField[];
  submitLabel: string;
  onSubmit: (values: Record<string, string>) => Promise<unknown>;
}) {
  const { t } = useTranslation("acp");
  const { open, onOpenChange, fields } = props;
  const [values, setValues] = useState<Record<string, string>>({});
  useEffect(() => {
    if (open) {
      setValues(Object.fromEntries(fields.map((field) => [field.key, field.defaultValue ?? ""])));
    }
    // The fields belong to the dialog that opens; a new one starts blank.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, fields]);
  const { busy, error, submit } = useDialogSubmit(open);
  const blank = props.fields.some(
    (field) => field.required && !(values[field.key] ?? "").trim(),
  );
  const close = (next: boolean) => {
    if (!busy) onOpenChange(next);
  };
  const submitNow = async () => {
    const trimmed = Object.fromEntries(
      Object.entries(values).map(([key, value]) => [key, value.trim()]),
    );
    if (await submit(() => props.onSubmit(trimmed))) onOpenChange(false);
  };

  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogContent className="sm:max-w-md" data-testid="acp-git-prompt">
        <DialogHeader>
          <DialogTitle>{props.title}</DialogTitle>
          {props.description ? <DialogDescription>{props.description}</DialogDescription> : null}
        </DialogHeader>
        <form
          className="space-y-3"
          onSubmit={(event) => {
            event.preventDefault();
            if (!busy && !blank) void submitNow();
          }}
        >
          {fields.map((field) => (
            <label key={field.key} className="block space-y-1">
              <span className="text-xs font-medium text-muted-foreground">{field.label}</span>
              {field.multiline ? (
                <Textarea
                  data-testid={`acp-git-field-${field.key}`}
                  value={values[field.key] ?? ""}
                  placeholder={field.placeholder}
                  rows={3}
                  className="min-h-16 text-sm"
                  onChange={(event) =>
                    setValues((current) => ({ ...current, [field.key]: event.target.value }))
                  }
                />
              ) : (
                <Input
                  data-testid={`acp-git-field-${field.key}`}
                  value={values[field.key] ?? ""}
                  placeholder={field.placeholder}
                  autoComplete="off"
                  spellCheck={false}
                  onChange={(event) =>
                    setValues((current) => ({ ...current, [field.key]: event.target.value }))
                  }
                />
              )}
              {field.hint ? (
                <span className="block text-xs text-muted-foreground">{field.hint}</span>
              ) : null}
            </label>
          ))}
          {error !== null ? (
            <pre className="max-h-32 overflow-auto whitespace-pre-wrap rounded-md border border-warning/30 bg-warning/10 px-2 py-1.5 font-mono text-[11px] text-foreground">
              {error}
            </pre>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={() => close(false)}>
              {t("workspace.git.cancel")}
            </Button>
            <Button type="submit" disabled={busy || blank} data-testid="acp-git-prompt-submit">
              {busy ? <LoaderCircle className="size-3 motion-safe:animate-spin" /> : null}
              {props.submitLabel}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export type GitPickItem<T> = {
  value: T;
  label: string;
  description?: string;
  /** Extra words that match the filter but are not shown as the label. */
  keywords?: string;
  disabled?: boolean;
};

/** A searchable list; picking an item calls `onPick` and closes. */
export function GitQuickPickDialog<T extends string>(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  placeholder?: string;
  items: GitPickItem<T>[];
  /** `busy` keeps the dialog open while the choice is carried out. */
  onPick: (item: GitPickItem<T>) => Promise<unknown>;
  leading?: ReactNode;
}) {
  const { open, onOpenChange, items } = props;
  const { t } = useTranslation("acp");
  const [filter, setFilter] = useState("");
  const { busy, error, submit } = useDialogSubmit(open);
  const inputRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (open) setFilter("");
  }, [open]);
  useEffect(() => {
    if (open) inputRef.current?.focus();
  }, [open]);
  const query = filter.trim().toLowerCase();
  const shown = query
    ? items.filter((item) =>
        [item.label, item.description ?? "", item.keywords ?? ""]
          .join(" ")
          .toLowerCase()
          .includes(query),
      )
    : items;
  const close = (next: boolean) => {
    if (!busy) onOpenChange(next);
  };
  const pick = async (item: GitPickItem<T>) => {
    if (busy || item.disabled) return;
    if (await submit(() => props.onPick(item))) onOpenChange(false);
  };

  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogContent className="sm:max-w-md" data-testid="acp-git-quick-pick">
        <DialogHeader>
          <DialogTitle>{props.title}</DialogTitle>
        </DialogHeader>
        <div className="flex h-8 items-center gap-2 rounded-md border border-input bg-background px-2">
          <Search className="size-3.5 shrink-0 text-muted-foreground" />
          <input
            ref={inputRef}
            data-testid="acp-git-quick-pick-input"
            type="text"
            value={filter}
            placeholder={props.placeholder ?? t("workspace.git.filterPlaceholder")}
            aria-label={props.placeholder ?? t("workspace.git.filterPlaceholder")}
            onChange={(event) => setFilter(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && shown[0]) {
                event.preventDefault();
                void pick(shown[0]);
              }
            }}
            className="min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-muted-foreground"
          />
        </div>
        {error !== null ? (
          <pre className="max-h-32 overflow-auto whitespace-pre-wrap rounded-md border border-warning/30 bg-warning/10 px-2 py-1.5 font-mono text-[11px] text-foreground">
            {error}
          </pre>
        ) : null}
        <div className="max-h-72 overflow-auto" data-testid="acp-git-quick-pick-list">
          {shown.length === 0 ? (
            <p className="px-1 py-3 text-xs text-muted-foreground">{t("workspace.git.noMatches")}</p>
          ) : (
            shown.map((item) => (
              <button
                key={item.value}
                type="button"
                data-testid="acp-git-quick-pick-item"
                data-value={item.value}
                disabled={busy || item.disabled}
                onClick={() => void pick(item)}
                className={cn(
                  "flex w-full cursor-pointer items-baseline gap-2 rounded-md px-2 py-1.5 text-left hover:bg-accent disabled:cursor-default disabled:opacity-50",
                  busy && "cursor-wait",
                )}
              >
                <span className="min-w-0 flex-1 truncate text-sm">
                  {item.label}
                  {item.description ? (
                    <span className="ml-2 text-xs text-muted-foreground">{item.description}</span>
                  ) : null}
                </span>
                {item.disabled ? (
                  <span className="shrink-0 text-[11px] text-muted-foreground">{t("workspace.git.inWorktree")}</span>
                ) : null}
              </button>
            ))
          )}
        </div>
        {props.leading}
      </DialogContent>
    </Dialog>
  );
}

/** A question with one way out of it, for discarding and deleting. */
export function GitConfirmDialog(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: ReactNode;
  actionLabel: string;
  /** `default` for an action that only goes forward, such as staging. */
  tone?: "destructive" | "default";
  onConfirm: () => Promise<unknown>;
}) {
  const { open, onOpenChange } = props;
  const { t } = useTranslation("acp");
  const { busy, error, submit } = useDialogSubmit(open);
  const close = (next: boolean) => {
    if (!busy) onOpenChange(next);
  };
  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogContent className="sm:max-w-md" data-testid="acp-git-confirm">
        <DialogHeader>
          <DialogTitle>{props.title}</DialogTitle>
          {props.description ? <DialogDescription>{props.description}</DialogDescription> : null}
        </DialogHeader>
        {error !== null ? (
          <pre className="max-h-32 overflow-auto whitespace-pre-wrap rounded-md border border-warning/30 bg-warning/10 px-2 py-1.5 font-mono text-[11px] text-foreground">
            {error}
          </pre>
        ) : null}
        <DialogFooter>
          <Button type="button" variant="outline" disabled={busy} onClick={() => close(false)}>
            {t("workspace.git.cancel")}
          </Button>
          <Button
            type="button"
            variant={props.tone === "default" ? "default" : "destructive"}
            disabled={busy}
            data-testid="acp-git-confirm-action"
            onClick={async () => {
              if (await submit(props.onConfirm)) onOpenChange(false);
            }}
          >
            {busy ? <LoaderCircle className="size-3 motion-safe:animate-spin" /> : null}
            {props.actionLabel}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** A question the caller awaits: `ask` resolves when the dialog is answered. */
export function useGitQuestion() {
  const [confirmation, setConfirmation] = useState<{
    options: { title: string; description: ReactNode; actionLabel: string };
    resolve: (confirmed: boolean) => void;
  } | null>(null);
  const pending = useRef<typeof confirmation>(null);
  pending.current = confirmation;
  const ask = useCallback(
    (title: string, description: ReactNode, actionLabel: string) =>
      new Promise<boolean>((resolve) => {
        setConfirmation({ options: { title, description, actionLabel }, resolve });
      }),
    [],
  );
  const settle = (confirmed: boolean) => {
    const current = pending.current;
    setConfirmation(null);
    current?.resolve(confirmed);
  };
  const element = (
    <GitConfirmDialog
      open={confirmation !== null}
      onOpenChange={(open) => {
        if (!open) settle(false);
      }}
      title={confirmation?.options.title ?? ""}
      description={confirmation?.options.description}
      actionLabel={confirmation?.options.actionLabel ?? ""}
      onConfirm={async () => settle(true)}
    />
  );
  return { ask, element };
}

export function copyGitText(text: string): Promise<void> {
  return navigator.clipboard
    ? navigator.clipboard.writeText(text).catch(() => {})
    : Promise.resolve();
}
