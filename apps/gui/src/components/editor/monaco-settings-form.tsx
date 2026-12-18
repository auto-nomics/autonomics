import { useState, useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  getMonacoPreferences, MONACO_THEMES, monacoOptionNames,
  parseMonacoPreferences, saveMonacoPreferences, subscribeMonacoPreferences,
} from "./monaco-preferences";
import { applyMonacoSystemTheme } from "./monaco-theme";

export function MonacoSettingsForm() {
  const { t } = useTranslation("system");
  const preferences = useSyncExternalStore(subscribeMonacoPreferences, getMonacoPreferences, getMonacoPreferences);
  const [draft, setDraft] = useState<string | null>(null);
  const [status, setStatus] = useState<"saved" | "failed" | null>(null);
  const json = draft ?? JSON.stringify(preferences, null, 2);
  const setJson = (value: string) => {
    setDraft(value);
    setStatus(null);
  };
  const parsed = parseMonacoPreferences(json);
  const options = "options" in parsed ? parsed.options : {};
  const error = "error" in parsed ? parsed.error : null;
  const update = (patch: Record<string, unknown>) => {
    setJson(JSON.stringify({ ...options, ...patch }, null, 2));
  };
  const apply = () => {
    if (error) return;
    if (saveMonacoPreferences(options)) {
      applyMonacoSystemTheme();
      setDraft(null);
      setStatus("saved");
    } else setStatus("failed");
  };
  const selectClass = "h-8 w-full rounded-lg border border-input bg-background px-2 text-sm";

  return (
    <div className="space-y-4">
      <fieldset disabled={Boolean(error)} className="grid grid-cols-2 gap-3 disabled:opacity-60 sm:grid-cols-3">
        <label className="space-y-1 text-xs">
          <span>{t("monaco.fontSize")}</span>
          <Input type="number" min={6} max={100} value={options.fontSize ?? 14}
            onChange={(event) => update({ fontSize: event.currentTarget.valueAsNumber || undefined })} />
        </label>
        <label className="space-y-1 text-xs">
          <span>{t("monaco.tabSize")}</span>
          <Input type="number" min={1} max={32} value={options.tabSize ?? 4}
            onChange={(event) => update({ detectIndentation: false, tabSize: event.currentTarget.valueAsNumber || undefined })} />
        </label>
        <label className="space-y-1 text-xs">
          <span>{t("monaco.theme")}</span>
          <select className={selectClass} value={options.theme ?? "app-system"} onChange={(event) => update({ theme: event.currentTarget.value })}>
            {MONACO_THEMES.map((theme) => <option key={theme} value={theme}>{theme === "app-system" ? t("monaco.appTheme") : theme}</option>)}
          </select>
        </label>
        <label className="space-y-1 text-xs">
          <span>{t("monaco.wordWrap")}</span>
          <select className={selectClass} value={options.wordWrap ?? "off"} onChange={(event) => update({ wordWrap: event.currentTarget.value })}>
            {(["off", "on", "wordWrapColumn", "bounded"] as const).map((wrap) =>
              <option key={wrap} value={wrap}>{t(`monaco.wrap.${wrap}`)}</option>)}
          </select>
        </label>
        <label className="space-y-1 text-xs">
          <span>{t("monaco.lineNumbers")}</span>
          <select className={selectClass} value={typeof options.lineNumbers === "string" ? options.lineNumbers : "on"} onChange={(event) => update({ lineNumbers: event.currentTarget.value })}>
            {(["on", "off", "relative", "interval"] as const).map((mode) =>
              <option key={mode} value={mode}>{t(`monaco.lineNumberMode.${mode}`)}</option>)}
          </select>
        </label>
        <label className="flex items-center gap-2 self-end py-2 text-xs">
          <input type="checkbox" checked={options.minimap?.enabled ?? false}
            onChange={(event) => update({ minimap: { ...options.minimap, enabled: event.currentTarget.checked } })} />
          {t("monaco.minimap")}
        </label>
      </fieldset>
      <label className="space-y-1.5">
        <span className="text-sm font-medium">{t("monaco.json")}</span>
        <textarea spellCheck={false} value={json} aria-invalid={Boolean(error)}
          className="block h-44 w-full resize-y rounded-md border border-input bg-background p-3 font-mono text-xs"
          onChange={(event) => setJson(event.currentTarget.value)} />
      </label>
      {error && <p role="alert" className="text-xs text-destructive">{t(`monaco.error.${error.code}`, { option: error.option })}</p>}
      {status === "failed" && <p role="alert" className="text-xs text-destructive">{t("monaco.error.storage")}</p>}
      <details className="text-xs text-muted-foreground">
        <summary className="cursor-pointer">{t("monaco.availableOptions")}</summary>
        <div className="mt-2 max-h-28 overflow-y-auto break-words font-mono">{monacoOptionNames.join(", ")}</div>
      </details>
      <div className="flex flex-wrap items-center justify-end gap-2 border-t pt-3">
        {status === "saved" && <span role="status" className="mr-auto self-center text-xs text-muted-foreground">{t("monaco.applied")}</span>}
        <Button variant="ghost" onClick={() => setJson("{}")}>{t("monaco.reset")}</Button>
        <Button disabled={Boolean(error) || draft === null} onClick={apply}>{t("monaco.apply")}</Button>
      </div>
    </div>
  );
}
