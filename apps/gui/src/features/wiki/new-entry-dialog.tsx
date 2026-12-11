import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { bumpWikiRevision } from "./wiki-state";
import { ENTRY_KINDS, createEntryOfKind, entryKind, entryKindLabel, useNewEntryDraft, closeNewEntryDialog, patchNewEntryDraft } from "./entry-kinds";

/** Radio list of the entry kinds a new entry can be created as. */
export function EntryKindPicker({ value, onChange, disabled }: { value: string; onChange: (kind: string) => void; disabled?: boolean }) {
  const { t } = useTranslation("wiki");
  return <div role="radiogroup" aria-label={t("create.kindLabel")} className="grid gap-1">
    {ENTRY_KINDS.map(kind => <label key={kind.name}
        className="flex cursor-pointer items-start gap-2 rounded border px-3 py-2 text-sm data-[active=true]:border-primary">
      <input type="radio" name="wiki-entry-kind" className="mt-1" value={kind.name}
        checked={value === kind.name} disabled={disabled} onChange={() => onChange(kind.name)} />
      <span className="min-w-0">
        <span className="block font-medium">{entryKindLabel(kind)}</span>
        <span className="block text-muted-foreground">{t(`create.kindDesc.${kind.labelKey}`)}</span>
      </span>
    </label>)}
  </div>;
}

/**
 * The one "new entry" dialog. Every creation entry point opens it (or its kind
 * picker); what differs between kinds is only the empty body each one starts from.
 */
export function NewEntryDialog({ onCreated }: { onCreated: (id: string, title: string, kind: string) => void }) {
  const { t } = useTranslation("wiki");
  const draft = useNewEntryDraft();
  const [saving, setSaving] = useState(false);
  async function submit() {
    const kind = entryKind(draft.kind);
    const title = draft.title.trim() || `${entryKindLabel(kind)} ${new Date().toLocaleString()}`;
    setSaving(true);
    try {
      const created = await createEntryOfKind(kind.name, title);
      bumpWikiRevision();
      closeNewEntryDialog();
      onCreated(created.id, created.title, kind.name);
    } catch (cause) {
      toast.error((cause as Error).message);
    } finally {
      setSaving(false);
    }
  }

  return <Dialog open={draft.open} onOpenChange={open => { if (!open && !saving) closeNewEntryDialog(); }}>
    <DialogContent className="max-w-md">
      <DialogHeader>
        <DialogTitle>{t("create.title")}</DialogTitle>
        <DialogDescription>{t("create.description")}</DialogDescription>
      </DialogHeader>
      <EntryKindPicker value={draft.kind} onChange={kind => patchNewEntryDraft({ kind })} disabled={saving} />
      <Input aria-label={t("create.titleLabel")} placeholder={t("create.titlePlaceholder")} value={draft.title}
        disabled={saving} onChange={event => patchNewEntryDraft({ title: event.target.value })}
        onKeyDown={event => { if (event.key === "Enter" && !saving) void submit(); }} />
      <div className="flex justify-end">
        <Button disabled={saving} onClick={() => void submit()}>
          {saving ? <Loader2 className="size-4 animate-spin" /> : null}{t("create.submit")}
        </Button>
      </div>
    </DialogContent>
  </Dialog>;
}
