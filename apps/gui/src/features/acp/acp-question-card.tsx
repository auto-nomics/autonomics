import { useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { respondAcpPermission } from "./acp-api";
import type { PendingPermission, PermissionDecision, QuestionValue } from "./acp-types";

export function AcpQuestionCard({ request }: { request: PendingPermission }) {
  const { t } = useTranslation("acp");
  const fields = request.question?.fields ?? [];
  const [answers, setAnswers] = useState<Record<string, QuestionValue>>(() =>
    Object.fromEntries(fields.flatMap((field) =>
      field.default == null ? [] : [[field.key, field.default]],
    )),
  );
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  const ready = fields.every((field) => {
    const value = Object.hasOwn(answers, field.key) ? answers[field.key] : undefined;
    if (value === undefined) return !field.required;
    if (Array.isArray(value)) {
      return value.length >= (field.min_items ?? 0) && value.length <= (field.max_items ?? Infinity);
    }
    if (typeof value === "string") {
      const length = Array.from(value).length;
      return length >= (field.min_length ?? 0) && length <= (field.max_length ?? Infinity);
    }
    if (typeof value === "number") {
      return Number.isFinite(value) && (field.kind !== "integer" || Number.isInteger(value)) &&
        value >= (field.minimum ?? -Infinity) && value <= (field.maximum ?? Infinity);
    }
    return true;
  });

  const update = (key: string, value: QuestionValue | undefined) => {
    setAnswers((current) => {
      if (value !== undefined) return { ...current, [key]: value };
      const next = { ...current };
      delete next[key];
      return next;
    });
  };

  const respond = async (decision: PermissionDecision) => {
    setPending(true);
    setError(undefined);
    try {
      await respondAcpPermission(request.session_id, request.request_id, decision);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      setPending(false);
    }
  };

  const submit = () => void respond({ outcome: "answered", content: answers });
  const handleInputKey = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter" && !event.nativeEvent.isComposing) {
      event.preventDefault();
      if (ready && !pending) submit();
    }
  };

  return (
    <section aria-label={t("question.label")} className="m-2 space-y-3 rounded-lg border bg-background px-3 py-2 text-sm">
      {!request.turn_id && (
        <p className="break-words text-xs text-muted-foreground">
          {request.question_source
            ? t("question.subagent", { name: request.question_source })
            : t("question.background")}
        </p>
      )}
      <p className="whitespace-pre-wrap break-words font-medium">{request.title || t("question.label")}</p>
      <fieldset disabled={pending} className="max-h-[40vh] space-y-3 overflow-y-auto">
        {fields.map((field, index) => {
          const value = Object.hasOwn(answers, field.key) ? answers[field.key] : undefined;
          const id = `acp-question-${request.request_id}-${index}`;
          const multiple = field.kind === "array";
          const choiceField = field.choices.length > 0;
          return (
            <fieldset key={field.key} className="space-y-1">
              <legend className="text-xs font-medium">{field.label}{field.required && " *"}</legend>
              {field.description && <p className="whitespace-pre-wrap break-words text-xs text-muted-foreground">{field.description}</p>}
              {choiceField ? (
                <>
                  {!multiple && !field.required && (
                    <label className="flex items-center gap-2 text-xs">
                      <input type="radio" name={id} checked={value === undefined} onChange={() => update(field.key, undefined)} />
                      {t("question.choose")}
                    </label>
                  )}
                  {field.choices.map((choice) => (
                    <label key={choice.value} className="flex items-start gap-2 rounded-md px-1 py-1 hover:bg-muted">
                      <input
                        type={multiple ? "checkbox" : "radio"}
                        name={id}
                        className="mt-0.5"
                        checked={Array.isArray(value) ? value.includes(choice.value) : value === choice.value}
                        onChange={(event) => {
                          if (!multiple) {
                            update(field.key, choice.value);
                            return;
                          }
                          const selected = Array.isArray(value) ? value : [];
                          const next = event.target.checked ? [...selected, choice.value] : selected.filter((item) => item !== choice.value);
                          update(field.key, next.length || field.required ? next : undefined);
                        }}
                      />
                      <span className="min-w-0 break-words">
                        {choice.label}
                        {choice.description && <span className="block text-xs text-muted-foreground">{choice.description}</span>}
                      </span>
                    </label>
                  ))}
                </>
              ) : field.kind === "boolean" ? (
                <select
                  aria-label={field.label}
                  className="rounded-md border bg-background px-2 py-1 text-sm"
                  value={value === undefined ? "" : String(value)}
                  onChange={(event) => update(field.key, event.target.value ? event.target.value === "true" : undefined)}
                >
                  <option value="" disabled={field.required}>{t("question.choose")}</option>
                  <option value="true">{t("question.yes")}</option>
                  <option value="false">{t("question.no")}</option>
                </select>
              ) : (
                <Input
                  aria-label={field.label}
                  type={field.kind === "string" ? (field.secret ? "password" : "text") : "number"}
                  autoComplete={field.secret ? "off" : undefined}
                  step={field.kind === "integer" ? 1 : "any"}
                  value={typeof value === "string" || typeof value === "number" ? value : ""}
                  onKeyDown={handleInputKey}
                  onChange={(event) => {
                    const text = event.target.value;
                    update(field.key, field.kind === "string"
                      ? (text || field.required ? text : undefined)
                      : (text === "" ? undefined : event.target.valueAsNumber));
                  }}
                />
              )}
            </fieldset>
          );
        })}
      </fieldset>
      {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
      <div className="flex justify-end gap-2">
        <Button type="button" variant="ghost" size="sm" disabled={pending} onClick={() => void respond({ outcome: "cancelled" })}>
          {t("question.decline")}
        </Button>
        <Button type="button" size="sm" disabled={!ready || pending} onClick={submit}>
          {t("question.reply")}
        </Button>
      </div>
    </section>
  );
}
