import { useState } from "react";
import { useTranslation } from "react-i18next";
import { RotateCcw } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import {
  resetWikiPreferences,
  updateWikiPreferences,
  useWikiPreferences,
  type WikiEditingMode,
  type WikiPreferences,
  type WikiTilingPreset,
  type WikiViewMode,
} from "@/features/wiki";
import {
  SettingsCard,
  SettingsRow,
  SettingsSection,
} from "./settings-layout";

export function WikiPreferencesPanel({
  highlightedId,
}: {
  highlightedId: string | null;
}) {
  const { t } = useTranslation("system");
  const prefs = useWikiPreferences();
  const [resetting, setResetting] = useState(false);

  const patch = async <K extends keyof WikiPreferences>(
    key: K,
    value: WikiPreferences[K],
  ) => {
    try {
      await updateWikiPreferences({ [key]: value });
    } catch (cause) {
      toast.error(String(cause));
    }
  };

  const handleReset = async () => {
    setResetting(true);
    try {
      await resetWikiPreferences();
      toast.success(t("config.wikiPrefs.resetDone"));
    } catch (cause) {
      toast.error(String(cause));
    } finally {
      setResetting(false);
    }
  };

  return (
    <div className="space-y-6" data-settings-block="wiki-preferences">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1">
          <h2 className="text-base font-semibold tracking-tight text-foreground">
            {t("config.wikiPrefs.title")}
          </h2>
          <p className="text-sm text-muted-foreground">
            {t("config.wikiPrefs.intro")}
          </p>
        </div>
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={resetting}
          onClick={() => void handleReset()}
        >
          <RotateCcw className="mr-1.5 size-3.5" />
          {t("config.wikiPrefs.resetDefaults")}
        </Button>
      </div>

      <SettingsSection
        heading={t("config.wikiPrefs.canvasSection")}
        description={t("config.wikiPrefs.canvasSectionHint")}
      >
        <SettingsCard>
          <SettingsRow
            id="wiki-default-view-mode"
            highlighted={highlightedId === "wiki-default-view-mode"}
            title={t("config.wikiPrefs.defaultViewMode")}
            description={t("config.wikiPrefs.defaultViewModeHint")}
          >
            <Select
              value={prefs.default_view_mode}
              onValueChange={(value) => {
                if (value === "canvas" || value === "tiling") {
                  void patch("default_view_mode", value as WikiViewMode);
                }
              }}
            >
              <SelectTrigger aria-label={t("config.wikiPrefs.defaultViewMode")} className="min-w-44">
                <SelectValue>
                  {() =>
                    prefs.default_view_mode === "tiling"
                      ? t("config.wikiPrefs.viewModes.tiling")
                      : t("config.wikiPrefs.viewModes.canvas")
                  }
                </SelectValue>
              </SelectTrigger>
              <SelectContent align="end" alignItemWithTrigger={false}>
                <SelectItem value="canvas">{t("config.wikiPrefs.viewModes.canvas")}</SelectItem>
                <SelectItem value="tiling">{t("config.wikiPrefs.viewModes.tiling")}</SelectItem>
              </SelectContent>
            </Select>
          </SettingsRow>
          <SettingsRow
            id="wiki-tiling-preset"
            highlighted={highlightedId === "wiki-tiling-preset"}
            title={t("config.wikiPrefs.defaultTilingPreset")}
            description={t("config.wikiPrefs.defaultTilingPresetHint")}
          >
            <Select
              value={prefs.default_tiling_preset}
              onValueChange={(value) => {
                if (value === "bsp" || value === "master-stack") {
                  void patch("default_tiling_preset", value as WikiTilingPreset);
                }
              }}
            >
              <SelectTrigger
                aria-label={t("config.wikiPrefs.defaultTilingPreset")}
                className="min-w-44"
              >
                <SelectValue>
                  {() =>
                    prefs.default_tiling_preset === "master-stack"
                      ? t("config.wikiPrefs.tilingPresets.masterStack")
                      : t("config.wikiPrefs.tilingPresets.bsp")
                  }
                </SelectValue>
              </SelectTrigger>
              <SelectContent align="end" alignItemWithTrigger={false}>
                <SelectItem value="bsp">{t("config.wikiPrefs.tilingPresets.bsp")}</SelectItem>
                <SelectItem value="master-stack">
                  {t("config.wikiPrefs.tilingPresets.masterStack")}
                </SelectItem>
              </SelectContent>
            </Select>
          </SettingsRow>
          <SettingsRow
            id="wiki-snap-grid"
            highlighted={highlightedId === "wiki-snap-grid"}
            inlineOnMobile
            title={t("config.wikiPrefs.snapToGrid")}
            description={t("config.wikiPrefs.snapToGridHint")}
          >
            <Switch
              aria-label={t("config.wikiPrefs.snapToGrid")}
              checked={prefs.snap_to_grid}
              onCheckedChange={(checked) => void patch("snap_to_grid", Boolean(checked))}
            />
          </SettingsRow>
          <SettingsRow
            id="wiki-snap-objects"
            highlighted={highlightedId === "wiki-snap-objects"}
            inlineOnMobile
            title={t("config.wikiPrefs.snapToObjects")}
            description={t("config.wikiPrefs.snapToObjectsHint")}
          >
            <Switch
              aria-label={t("config.wikiPrefs.snapToObjects")}
              checked={prefs.snap_to_objects}
              onCheckedChange={(checked) => void patch("snap_to_objects", Boolean(checked))}
            />
          </SettingsRow>
          <SettingsRow
            id="wiki-default-readonly"
            highlighted={highlightedId === "wiki-default-readonly"}
            inlineOnMobile
            title={t("config.wikiPrefs.defaultReadonly")}
            description={t("config.wikiPrefs.defaultReadonlyHint")}
          >
            <Switch
              aria-label={t("config.wikiPrefs.defaultReadonly")}
              checked={prefs.default_readonly}
              onCheckedChange={(checked) => void patch("default_readonly", Boolean(checked))}
            />
          </SettingsRow>
        </SettingsCard>
      </SettingsSection>

      <SettingsSection
        heading={t("config.wikiPrefs.editorSection")}
        description={t("config.wikiPrefs.editorSectionHint")}
      >
        <SettingsCard>
          <SettingsRow
            id="wiki-editing-mode"
            highlighted={highlightedId === "wiki-editing-mode"}
            title={t("config.wikiPrefs.editingMode")}
            description={t("config.wikiPrefs.editingModeHint")}
          >
            <Select
              value={prefs.editing_mode}
              onValueChange={(value) => {
                if (value === "ir" || value === "sv") {
                  void patch("editing_mode", value as WikiEditingMode);
                }
              }}
            >
              <SelectTrigger aria-label={t("config.wikiPrefs.editingMode")} className="min-w-44">
                <SelectValue>
                  {() =>
                    prefs.editing_mode === "sv"
                      ? t("config.wikiPrefs.editingModes.sv")
                      : t("config.wikiPrefs.editingModes.ir")
                  }
                </SelectValue>
              </SelectTrigger>
              <SelectContent align="end" alignItemWithTrigger={false}>
                <SelectItem value="ir">{t("config.wikiPrefs.editingModes.ir")}</SelectItem>
                <SelectItem value="sv">{t("config.wikiPrefs.editingModes.sv")}</SelectItem>
              </SelectContent>
            </Select>
          </SettingsRow>
          <SettingsRow
            id="wiki-chinese-brackets"
            highlighted={highlightedId === "wiki-chinese-brackets"}
            inlineOnMobile
            title={t("config.wikiPrefs.chineseBrackets")}
            description={t("config.wikiPrefs.chineseBracketsHint")}
          >
            <Switch
              aria-label={t("config.wikiPrefs.chineseBrackets")}
              checked={prefs.chinese_bracket_conversion}
              onCheckedChange={(checked) =>
                void patch("chinese_bracket_conversion", Boolean(checked))
              }
            />
          </SettingsRow>
          <SettingsRow
            id="wiki-show-outline"
            highlighted={highlightedId === "wiki-show-outline"}
            inlineOnMobile
            title={t("config.wikiPrefs.showOutline")}
            description={t("config.wikiPrefs.showOutlineHint")}
          >
            <Switch
              aria-label={t("config.wikiPrefs.showOutline")}
              checked={prefs.show_outline_by_default}
              onCheckedChange={(checked) =>
                void patch("show_outline_by_default", Boolean(checked))
              }
            />
          </SettingsRow>
          <SettingsRow
            id="wiki-spellcheck"
            highlighted={highlightedId === "wiki-spellcheck"}
            inlineOnMobile
            title={t("config.wikiPrefs.spellcheck")}
            description={t("config.wikiPrefs.spellcheckHint")}
          >
            <Switch
              aria-label={t("config.wikiPrefs.spellcheck")}
              checked={prefs.spellcheck}
              onCheckedChange={(checked) => void patch("spellcheck", Boolean(checked))}
            />
          </SettingsRow>
        </SettingsCard>
      </SettingsSection>

      <SettingsSection
        heading={t("config.wikiPrefs.readingSection")}
        description={t("config.wikiPrefs.readingSectionHint")}
      >
        <SettingsCard>
          <SettingsRow
            id="wiki-hover-preview"
            highlighted={highlightedId === "wiki-hover-preview"}
            inlineOnMobile
            title={t("config.wikiPrefs.hoverPreview")}
            description={t("config.wikiPrefs.hoverPreviewHint")}
          >
            <Switch
              aria-label={t("config.wikiPrefs.hoverPreview")}
              checked={prefs.wikilink_hover_preview}
              onCheckedChange={(checked) =>
                void patch("wikilink_hover_preview", Boolean(checked))
              }
            />
          </SettingsRow>
          <SettingsRow
            id="wiki-show-properties"
            highlighted={highlightedId === "wiki-show-properties"}
            inlineOnMobile
            title={t("config.wikiPrefs.showProperties")}
            description={t("config.wikiPrefs.showPropertiesHint")}
          >
            <Switch
              aria-label={t("config.wikiPrefs.showProperties")}
              checked={prefs.show_properties_by_default}
              onCheckedChange={(checked) =>
                void patch("show_properties_by_default", Boolean(checked))
              }
            />
          </SettingsRow>
        </SettingsCard>
      </SettingsSection>
    </div>
  );
}
