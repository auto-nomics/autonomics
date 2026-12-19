import { useState } from "react";
import { X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button, buttonVariants } from "@/components/ui/button";
import type { SelectionIntent } from "@/features/acp";
import { openCurrentSelectionAssistant } from "@/features/context";

const STORAGE_KEY = "autonomics.selection-shortcuts";
const INTENTS = ["ask", "rewrite"] as const;
type Shortcuts = Partial<Record<SelectionIntent, string>>;

function readShortcuts(): Shortcuts {
  try {
    return JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}") ?? {};
  } catch {
    return {};
  }
}

function shortcutKey(event: KeyboardEvent) {
  if ((!event.ctrlKey && !event.metaKey) || !event.altKey || event.isComposing || event.getModifierState("AltGraph")) return null;
  const key = /^(?:Key|Digit)([A-Z0-9])$/.exec(event.code)?.[1];
  return key ? (event.shiftKey ? "Shift+" : "") + key : null;
}

export function handleSelectionShortcut(event: KeyboardEvent) {
  if (event.defaultPrevented || event.repeat) return false;
  const key = shortcutKey(event);
  if (!key) return false;
  if (event.target instanceof Element && (event.target.closest("[data-selection-assistant], [role=dialog]")
    || (event.target.closest("button, input, textarea, select, [contenteditable=true]")
      && !event.target.closest("[data-editor-model-selection]")))) return false;
  const shortcuts = readShortcuts();
  const intent = INTENTS.find(item => shortcuts[item] === key);
  return intent ? openCurrentSelectionAssistant(intent) : false;
}

export function SelectionShortcutSettings() {
  const { t } = useTranslation("context");
  const [shortcuts, setShortcuts] = useState(readShortcuts);
  const [recording, setRecording] = useState<SelectionIntent | null>(null);
  const modifier = /mac/i.test(navigator.platform) ? "⌘+⌥+" : "Ctrl+Alt+";

  function update(intent: SelectionIntent, key?: string) {
    const next = { ...shortcuts };
    const previous = INTENTS.find(item => next[item] === key);
    if (previous) delete next[previous];
    if (key) next[intent] = key;
    else delete next[intent];
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    setShortcuts(next);
    setRecording(null);
  }

  return <div className="space-y-1">
    {INTENTS.map(intent => {
      const label = t(intent === "ask" ? "assistant.modeAsk" : "assistant.modeRewrite");
      const key = shortcuts[intent];
      return <div key={intent} className="flex items-center justify-end gap-2">
        <span className="text-xs text-muted-foreground">{label}</span>
        <button type="button" className={buttonVariants({ size: "sm", variant: "outline" })}
          aria-label={t("assistant.setShortcut", { label })}
          aria-pressed={recording === intent} onClick={() => setRecording(intent)} onBlur={() => setRecording(null)}
          onKeyDown={event => {
            if (recording !== intent || event.key === "Tab") return;
            event.preventDefault();
            event.stopPropagation();
            const key = shortcutKey(event.nativeEvent);
            if (key) update(intent, key);
            else if (event.key === "Escape") setRecording(null);
          }}>
          {recording === intent ? t("assistant.recordShortcut") : key ? modifier + key : t("assistant.unassigned")}
        </button>
        <Button type="button" size="icon-sm" variant="ghost" disabled={!key}
          aria-label={t("assistant.clearShortcut", { label })} onClick={() => update(intent)}><X /></Button>
      </div>;
    })}
  </div>;
}
