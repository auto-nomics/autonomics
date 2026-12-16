import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Eye, EyeOff, RefreshCw, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { gatewayRequest } from "@/gateway";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  SettingsCard,
  SettingsCardFooter,
  SettingsRow,
  SettingsSection,
} from "./settings-layout";

type ConfigSource = "default" | "db" | "env" | "cli";

type ConfigFieldOrigin = {
  source: ConfigSource;
  env?: string;
};

type ConfigSectionResponse = {
  namespace: string;
  restart_required: boolean;
  values: Record<string, string | number | boolean | null>;
  sources: Record<string, ConfigFieldOrigin>;
};

type ConfigUpdateResponse = {
  namespace: string;
  restart_required: boolean;
  applied: Record<string, unknown>;
  overridden: Record<string, string>;
};

type ResourceFieldDef = {
  key: string;
  labelKey: string;
  hintKey: string;
  secret?: boolean;
  placeholder?: string;
  envVar: string;
};

type ResourceGroupDef = {
  id: string;
  targetId: string;
  titleKey: string;
  descriptionKey: string;
  fields: ResourceFieldDef[];
};

const RESOURCE_GROUPS: ResourceGroupDef[] = [
  {
    id: "pubmed",
    targetId: "ext-pubmed",
    titleKey: "config.externalResources.groups.pubmed.title",
    descriptionKey: "config.externalResources.groups.pubmed.description",
    fields: [
      {
        key: "pubmed_api_key",
        labelKey: "config.externalResources.fields.pubmedApiKey",
        hintKey: "config.externalResources.fields.pubmedApiKeyHint",
        secret: true,
        envVar: "EUTILS_API_KEY",
      },
      {
        key: "pubmed_email",
        labelKey: "config.externalResources.fields.pubmedEmail",
        hintKey: "config.externalResources.fields.pubmedEmailHint",
        placeholder: "agentik@localhost",
        envVar: "EUTILS_EMAIL",
      },
      {
        key: "pubmed_tool",
        labelKey: "config.externalResources.fields.pubmedTool",
        hintKey: "config.externalResources.fields.pubmedToolHint",
        placeholder: "agentik",
        envVar: "EUTILS_TOOL",
      },
    ],
  },
  {
    id: "openalex",
    targetId: "ext-openalex",
    titleKey: "config.externalResources.groups.openalex.title",
    descriptionKey: "config.externalResources.groups.openalex.description",
    fields: [
      {
        key: "openalex_api_key",
        labelKey: "config.externalResources.fields.openalexApiKey",
        hintKey: "config.externalResources.fields.openalexApiKeyHint",
        secret: true,
        envVar: "OPENALEX_API_KEY",
      },
    ],
  },
  {
    id: "crossref",
    targetId: "ext-crossref",
    titleKey: "config.externalResources.groups.crossref.title",
    descriptionKey: "config.externalResources.groups.crossref.description",
    fields: [
      {
        key: "crossref_mailto",
        labelKey: "config.externalResources.fields.crossrefMailto",
        hintKey: "config.externalResources.fields.crossrefMailtoHint",
        placeholder: "researcher@example.org",
        envVar: "CROSSREF_MAILTO",
      },
      {
        key: "crossref_plus_api_token",
        labelKey: "config.externalResources.fields.crossrefPlusToken",
        hintKey: "config.externalResources.fields.crossrefPlusTokenHint",
        secret: true,
        envVar: "CROSSREF_PLUS_API_TOKEN",
      },
    ],
  },
  {
    id: "semantic-scholar",
    targetId: "ext-semantic-scholar",
    titleKey: "config.externalResources.groups.semanticScholar.title",
    descriptionKey: "config.externalResources.groups.semanticScholar.description",
    fields: [
      {
        key: "semantic_scholar_api_key",
        labelKey: "config.externalResources.fields.s2ApiKey",
        hintKey: "config.externalResources.fields.s2ApiKeyHint",
        secret: true,
        envVar: "S2_API_KEY",
      },
    ],
  },
  {
    id: "mineru",
    targetId: "ext-mineru",
    titleKey: "config.externalResources.groups.mineru.title",
    descriptionKey: "config.externalResources.groups.mineru.description",
    fields: [
      {
        key: "mineru_api_key",
        labelKey: "config.externalResources.fields.mineruApiKey",
        hintKey: "config.externalResources.fields.mineruApiKeyHint",
        secret: true,
        envVar: "MINERU_API_KEY",
      },
      {
        key: "mineru_api_url",
        labelKey: "config.externalResources.fields.mineruApiUrl",
        hintKey: "config.externalResources.fields.mineruApiUrlHint",
        placeholder: "https://mineru.net",
        envVar: "MINERU_API_URL",
      },
    ],
  },
  {
    id: "opengwas",
    targetId: "ext-opengwas",
    titleKey: "config.externalResources.groups.opengwas.title",
    descriptionKey: "config.externalResources.groups.opengwas.description",
    fields: [
      {
        key: "opengwas_token",
        labelKey: "config.externalResources.fields.opengwasToken",
        hintKey: "config.externalResources.fields.opengwasTokenHint",
        secret: true,
        envVar: "OPENGWAS_TOKEN",
      },
      {
        key: "opengwas_cache_dir",
        labelKey: "config.externalResources.fields.opengwasCacheDir",
        hintKey: "config.externalResources.fields.opengwasCacheDirHint",
        placeholder: "~/.cache/opengwas",
        envVar: "OPENGWAS_CACHE_DIR",
      },
    ],
  },
];

function stringValue(value: string | number | boolean | null | undefined): string {
  return typeof value === "string" ? value : "";
}

export function ExternalResourcesPanel({
  highlightedId,
}: {
  highlightedId: string | null;
}) {
  const { t } = useTranslation("system");
  const [section, setSection] = useState<ConfigSectionResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [revealed, setRevealed] = useState<Record<string, boolean>>({});
  const [savingGroup, setSavingGroup] = useState<string | null>(null);
  const [clearingKey, setClearingKey] = useState<string | null>(null);

  const loadSection = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const response = (await gatewayRequest(
        "GET",
        "/config/external.resources",
      )) as ConfigSectionResponse;
      setSection(response);
      const nextDrafts: Record<string, string> = {};
      for (const group of RESOURCE_GROUPS) {
        for (const field of group.fields) {
          nextDrafts[field.key] = field.secret ? "" : stringValue(response.values[field.key]);
        }
      }
      setDrafts(nextDrafts);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadSection();
  }, [loadSection]);

  const groupDirty = (group: ResourceGroupDef): boolean => {
    if (!section) return false;
    return group.fields.some((field) => {
      const draft = (drafts[field.key] ?? "").trim();
      if (field.secret) {
        return draft.length > 0;
      }
      const saved = stringValue(section.values[field.key]).trim();
      return draft !== saved;
    });
  };

  const saveGroup = async (group: ResourceGroupDef) => {
    if (!section) return;
    const payload: Record<string, string | null> = {};
    for (const field of group.fields) {
      const draft = (drafts[field.key] ?? "").trim();
      if (field.secret) {
        if (draft.length > 0) {
          payload[field.key] = draft;
        }
      } else {
        const saved = stringValue(section.values[field.key]).trim();
        if (draft !== saved) {
          payload[field.key] = draft.length > 0 ? draft : null;
        }
      }
    }
    if (Object.keys(payload).length === 0) return;

    setSavingGroup(group.id);
    try {
      const result = (await gatewayRequest(
        "PUT",
        "/config/external.resources",
        payload,
      )) as ConfigUpdateResponse;
      await loadSection();
      const overriddenVars = Object.values(result.overridden ?? {});
      if (overriddenVars.length > 0) {
        toast.warning(
          t("config.externalResources.savedWithEnvOverride", {
            service: t(group.titleKey),
            vars: overriddenVars.join(", "),
          }),
        );
      } else {
        toast.success(
          t("config.externalResources.saved", { service: t(group.titleKey) }),
        );
      }
    } catch (cause) {
      toast.error(String(cause));
    } finally {
      setSavingGroup(null);
    }
  };

  const clearField = async (group: ResourceGroupDef, field: ResourceFieldDef) => {
    setClearingKey(field.key);
    try {
      await gatewayRequest("PUT", "/config/external.resources", {
        [field.key]: null,
      });
      await loadSection();
      toast.success(
        t("config.externalResources.cleared", {
          service: t(group.titleKey),
          field: t(field.labelKey),
        }),
      );
    } catch (cause) {
      toast.error(String(cause));
    } finally {
      setClearingKey(null);
    }
  };

  const renderOriginBadge = (field: ResourceFieldDef) => {
    const origin = section?.sources[field.key];
    const value = section?.values[field.key];
    const configured = value !== null && value !== undefined && value !== "";

    if (origin?.source === "env" && origin.env) {
      return (
        <Badge variant="outline" className="border-amber-500/50 text-amber-600 dark:text-amber-400">
          {t("config.externalResources.envOverrideBadge", { env: origin.env })}
        </Badge>
      );
    }
    if (field.secret) {
      return (
        <Badge variant={configured ? "secondary" : "outline"}>
          {configured ? t("config.configured") : t("config.notConfigured")}
        </Badge>
      );
    }
    if (origin?.source === "db") {
      return (
        <Badge variant="secondary">
          {t("config.externalResources.savedBadge")}
        </Badge>
      );
    }
    return null;
  };

  if (loading && !section) {
    return (
      <div className="py-8 text-sm text-muted-foreground">
        {t("config.loading")}
      </div>
    );
  }

  if (error) {
    return (
      <SettingsCard>
        <SettingsRow
          title={t("config.externalResources.title")}
          description={t("config.loadFailed", { error })}
        >
          <Button type="button" size="sm" variant="outline" onClick={() => void loadSection()}>
            {t("config.tryAgain")}
          </Button>
        </SettingsRow>
      </SettingsCard>
    );
  }

  return (
    <div className="space-y-6" data-settings-block="external-resources">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1">
          <h2 className="text-base font-semibold tracking-tight text-foreground">
            {t("config.externalResources.title")}
          </h2>
          <p className="text-sm text-muted-foreground">
            {t("config.externalResources.intro")}
          </p>
        </div>
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={loading}
          onClick={() => void loadSection()}
        >
          <RefreshCw className="mr-1.5 size-3.5" />
          {t("config.reload")}
        </Button>
      </div>

      {RESOURCE_GROUPS.map((group) => {
        const dirty = groupDirty(group);
        const busy = savingGroup === group.id;
        return (
          <SettingsSection
            key={group.id}
            heading={t(group.titleKey)}
            description={t(group.descriptionKey)}
          >
            <form
              onSubmit={(event) => {
                event.preventDefault();
                void saveGroup(group);
              }}
            >
              <SettingsCard>
                {group.fields.map((field, index) => {
                  const value = section?.values[field.key];
                  const origin = section?.sources[field.key];
                  const configured =
                    value !== null && value !== undefined && value !== "";
                  const canClear =
                    configured && origin?.source !== "env";
                  const shown = Boolean(revealed[field.key]);

                  return (
                    <SettingsRow
                      key={field.key}
                      id={index === 0 ? group.targetId : `${group.targetId}-${field.key}`}
                      highlighted={index === 0 && highlightedId === group.targetId}
                      title={t(field.labelKey)}
                      badge={renderOriginBadge(field)}
                      description={t(field.hintKey, { env: field.envVar })}
                    >
                      <div className="flex w-full items-center gap-1.5 sm:w-80">
                        <div className="relative flex-1">
                          <Input
                            aria-label={t(field.labelKey)}
                            type={field.secret && !shown ? "password" : "text"}
                            inputMode={
                              field.key.includes("email") || field.key.includes("mailto")
                                ? "email"
                                : field.key.includes("url")
                                  ? "url"
                                  : undefined
                            }
                            autoCapitalize="none"
                            autoCorrect="off"
                            autoComplete="off"
                            spellCheck={false}
                            className={field.secret ? "pr-8" : undefined}
                            placeholder={
                              field.secret
                                ? configured
                                  ? t("config.externalResources.secretConfiguredPlaceholder")
                                  : t("config.externalResources.secretEmptyPlaceholder")
                                : field.placeholder
                            }
                            value={drafts[field.key] ?? ""}
                            onChange={(event) =>
                              setDrafts((current) => ({
                                ...current,
                                [field.key]: event.target.value,
                              }))
                            }
                          />
                          {field.secret && (
                            <button
                              type="button"
                              aria-label={
                                shown
                                  ? t("config.externalResources.hideSecret")
                                  : t("config.externalResources.showSecret")
                              }
                              onClick={() =>
                                setRevealed((current) => ({
                                  ...current,
                                  [field.key]: !current[field.key],
                                }))
                              }
                              className="absolute right-1.5 top-1/2 grid size-6 -translate-y-1/2 place-items-center rounded text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                            >
                              {shown ? (
                                <EyeOff className="size-3.5" />
                              ) : (
                                <Eye className="size-3.5" />
                              )}
                            </button>
                          )}
                        </div>
                        {canClear && (
                          <Button
                            type="button"
                            size="icon-sm"
                            variant="ghost"
                            title={t("config.externalResources.clearField")}
                            aria-label={t("config.externalResources.clearField")}
                            disabled={clearingKey === field.key || busy}
                            onClick={() => void clearField(group, field)}
                          >
                            <Trash2 className="size-3.5 text-muted-foreground" />
                          </Button>
                        )}
                      </div>
                    </SettingsRow>
                  );
                })}
                <SettingsCardFooter>
                  <Button type="submit" size="sm" disabled={!dirty || busy}>
                    {busy ? t("config.saving") : t("config.save")}
                  </Button>
                </SettingsCardFooter>
              </SettingsCard>
            </form>
          </SettingsSection>
        );
      })}
    </div>
  );
}
