import { useState, useSyncExternalStore, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import {
  getMonacoPreferences,
  MONACO_DEFAULT_OPTIONS,
  MONACO_THEMES,
  saveMonacoPreferences,
  subscribeMonacoPreferences,
  type MonacoPreferences,
} from "./monaco-preferences";
import { applyMonacoSystemTheme } from "./monaco-theme";

const wrapModes = ["off", "on", "wordWrapColumn", "bounded"] as const;
const lineNumberModes = ["on", "off", "relative", "interval"] as const;

export function MonacoSettingsForm() {
  const { t } = useTranslation("system");
  const preferences = useSyncExternalStore(subscribeMonacoPreferences, getMonacoPreferences, getMonacoPreferences);
  const [draft, setDraft] = useState<MonacoPreferences | null>(null);
  const [status, setStatus] = useState<"saved" | "failed" | null>(null);
  const options = draft ?? preferences;
  const wordWrap = options.wordWrap ?? "off";
  const update = (patch: MonacoPreferences) => {
    setDraft((current) => ({ ...(current ?? preferences), ...patch }));
    setStatus(null);
  };

  const apply = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (draft === null) return;
    if (saveMonacoPreferences(draft)) {
      applyMonacoSystemTheme();
      setDraft(null);
      setStatus("saved");
    } else {
      setStatus("failed");
    }
  };

  const themeItems = MONACO_THEMES.map((theme) => ({ value: theme, label: theme === "app-system" ? t("monaco.appTheme") : theme }));
  const wrapItems = wrapModes.map((mode) => ({ value: mode, label: t(`monaco.wrap.${mode}`) }));
  const lineNumberItems = lineNumberModes.map((mode) => ({ value: mode, label: t(`monaco.lineNumberMode.${mode}`) }));

  return (
    <form className="space-y-4" onSubmit={apply}>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3">
        <div className="grid gap-1 text-xs">
          <span>{t("monaco.theme")}</span>
          <Select items={themeItems} value={options.theme ?? "app-system"} onValueChange={(value) => update({ theme: value ?? undefined })}>
            <SelectTrigger aria-label={t("monaco.theme")} className="h-8 w-full text-sm">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {themeItems.map((theme) => <SelectItem key={theme.value} value={theme.value}>{theme.label}</SelectItem>)}
            </SelectContent>
          </Select>
        </div>
        <label className="grid gap-1 text-xs">
          <span>{t("monaco.fontSize")}</span>
          <Input type="number" required min={6} max={100} step="any"
            value={Number.isNaN(options.fontSize) ? "" : (options.fontSize ?? 14)}
            onChange={(event) => update({ fontSize: event.currentTarget.valueAsNumber })} />
        </label>
        <label className="grid gap-1 text-xs">
          <span>{t("monaco.fontFamily")}</span>
          <Input value={options.fontFamily ?? ""} placeholder={t("monaco.defaultFont")}
            onChange={(event) => update({ fontFamily: event.currentTarget.value || undefined })} />
        </label>
        <label className="grid gap-1 text-xs">
          <span>{t("monaco.tabSize")}</span>
          <Input type="number" required min={1}
            value={Number.isNaN(options.tabSize) ? "" : (options.tabSize ?? MONACO_DEFAULT_OPTIONS.tabSize)}
            onChange={(event) => update({ detectIndentation: false, tabSize: event.currentTarget.valueAsNumber })} />
        </label>
        <div className="grid gap-1 text-xs">
          <span>{t("monaco.wordWrap")}</span>
          <Select items={wrapItems} value={wordWrap}
            onValueChange={(value) => update({ wordWrap: wrapModes.find((mode) => mode === value) })}>
            <SelectTrigger aria-label={t("monaco.wordWrap")} className="h-8 w-full text-sm">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {wrapItems.map((mode) => <SelectItem key={mode.value} value={mode.value}>{mode.label}</SelectItem>)}
            </SelectContent>
          </Select>
        </div>
        <label className="grid gap-1 text-xs">
          <span>{t("monaco.wordWrapColumn")}</span>
          <Input type="number" required min={1} max={1073741824}
            value={Number.isNaN(options.wordWrapColumn) ? "" : (options.wordWrapColumn ?? 80)}
            onChange={(event) => update({ wordWrapColumn: event.currentTarget.valueAsNumber })} />
        </label>
        <div className="grid gap-1 text-xs">
          <span>{t("monaco.lineNumbers")}</span>
          <Select items={lineNumberItems} value={typeof options.lineNumbers === "string" ? options.lineNumbers : "on"}
            onValueChange={(value) => update({ lineNumbers: lineNumberModes.find((mode) => mode === value) })}>
            <SelectTrigger aria-label={t("monaco.lineNumbers")} className="h-8 w-full text-sm">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {lineNumberItems.map((mode) => <SelectItem key={mode.value} value={mode.value}>{mode.label}</SelectItem>)}
            </SelectContent>
          </Select>
        </div>
      </div>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3">
        <label className="flex items-center gap-2 text-sm">
          <input type="checkbox" checked={options.detectIndentation ?? MONACO_DEFAULT_OPTIONS.detectIndentation}
            onChange={(event) => update({ detectIndentation: event.currentTarget.checked })} />
          {t("monaco.detectIndentation")}
        </label>
        <label className="flex items-center gap-2 text-sm">
          <input type="checkbox" checked={options.insertSpaces ?? MONACO_DEFAULT_OPTIONS.insertSpaces}
            onChange={(event) => update({ detectIndentation: false, insertSpaces: event.currentTarget.checked })} />
          {t("monaco.insertSpaces")}
        </label>
        <label className="flex items-center gap-2 text-sm">
          <input type="checkbox" checked={options.minimap?.enabled ?? MONACO_DEFAULT_OPTIONS.minimap.enabled}
            onChange={(event) => update({ minimap: { ...options.minimap, enabled: event.currentTarget.checked } })} />
          {t("monaco.minimap")}
        </label>
      </div>
      {status === "failed" && <p role="alert" className="text-xs text-destructive">{t("monaco.error.storage")}</p>}
      <div className="flex flex-wrap items-center justify-end gap-2 border-t pt-3">
        {status === "saved" && <span role="status" className="mr-auto self-center text-xs text-muted-foreground">{t("monaco.applied")}</span>}
        <Button type="button" variant="ghost" onClick={() => {
          setDraft({});
          setStatus(null);
        }}>{t("monaco.reset")}</Button>
        <Button type="submit" disabled={draft === null}>{t("monaco.apply")}</Button>
      </div>
    </form>
  );
}
