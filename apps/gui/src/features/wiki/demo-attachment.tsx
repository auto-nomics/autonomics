import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Code2 } from "lucide-react";
import { DemoPlayer } from "./demo-player";
import { buildDemoDocument } from "./demo-sandbox";
import { parseDemoBlock, type DemoReference } from "./demo-reference";
import { getWikiDemo, saveWikiDemo } from "./wiki-api";
import type { DemoAttachmentResponse } from "./wiki-types";

const starter = `import { Demo, Panel } from "@autonomics/agent-demo";

export default function Example() {
  return (
    <Demo title="My demonstration">
      <Panel>Explain the concept here.</Panel>
    </Demo>
  );
}`;

function downloadFile(content: string, name: string, mime: string) {
  const url = URL.createObjectURL(new Blob([content], { type: mime }));
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** Edit a demo cell in place: edit TSX source, preview live, export HTML, and save as an immutable attachment revision. */
export function DemoCellEditor({ entryId, attachmentId, initialFilename, saving: parentSaving, onCancel, onSave }: {
  entryId: string;
  attachmentId?: string;
  initialFilename?: string;
  saving?: boolean;
  onCancel: () => void;
  onSave: (result: DemoAttachmentResponse) => Promise<boolean>;
}) {
  const { t } = useTranslation("wiki");
  const id = useId();
  const [filename, setFilename] = useState(initialFilename || "demo.tsx");
  const [source, setSource] = useState(attachmentId ? "" : starter);
  const [previousId, setPreviousId] = useState(attachmentId);
  const [loading, setLoading] = useState(!!attachmentId);
  const [saving, setSaving] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    if (!attachmentId) return;
    let active = true;
    void getWikiDemo(entryId, attachmentId).then(data => {
      if (!active) return;
      setFilename(data.attachment.filename);
      setSource(data.source);
    }).catch(cause => { if (active) setError(String(cause)); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [entryId, attachmentId]);

  const busy = saving || Boolean(parentSaving);

  async function commit() {
    setSaving(true);
    setError("");
    try {
      const result = await saveWikiDemo(entryId, filename.trim(), source, previousId);
      setPreviousId(result.attachment.attachment_id ?? result.attachment.id);
      await onSave(result);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setSaving(false);
    }
  }

  async function exportHtml() {
    setExporting(true);
    setError("");
    try {
      const name = filename.trim().replace(/\.tsx$/i, "") || "demo";
      downloadFile(await buildDemoDocument(source, name), name + ".html", "text/html;charset=utf-8");
    } catch (cause) {
      setError(String(cause));
    } finally {
      setExporting(false);
    }
  }

  if (loading) {
    return <div className="flex flex-col gap-2 text-sm">
      <p role="status" className="m-0 text-xs text-muted-foreground">{t("demo.loading")}</p>
      <div className="flex justify-end gap-2 border-t pt-2">
        <Button size="sm" variant="ghost" onClick={onCancel}>取消</Button>
      </div>
    </div>;
  }

  return <div className="flex flex-col gap-3 text-sm">
    <p className="m-0 text-xs text-muted-foreground">{t("demo.editorHint")}</p>
    <div className="grid gap-1.5">
      <label htmlFor={id + "-filename"} className="text-xs font-medium">{t("demo.filename")}</label>
      <input id={id + "-filename"} className="rounded border bg-background px-2 py-1 text-sm" value={filename}
        onChange={event => setFilename(event.currentTarget.value)} />
      <label htmlFor={id + "-source"} className="text-xs font-medium">{t("demo.source")}</label>
      <textarea id={id + "-source"} autoFocus={!attachmentId} spellCheck={false} rows={12}
        className="max-h-[40vh] resize-y rounded border bg-background p-2 font-mono text-xs"
        value={source} onChange={event => setSource(event.currentTarget.value)} />
    </div>
    <DemoPlayer title={t("demo.draftPreview")} loadSource={async () => source} />
    {error && <p role="alert" className="m-0 text-xs text-destructive">{error}</p>}
    <div className="flex flex-wrap items-center justify-between gap-2 border-t pt-2">
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" variant="outline" disabled={!source}
          onClick={() => downloadFile(source, filename, "text/plain;charset=utf-8")}>{t("demo.download")}</Button>
        <Button size="sm" variant="outline" disabled={!source.trim() || exporting} onClick={() => void exportHtml()}>
          {t("demo.exportHtml")}
        </Button>
      </div>
      <div className="flex items-center gap-2">
        <Button size="sm" variant="ghost" disabled={busy} onClick={onCancel}>取消</Button>
        <Button size="sm" disabled={busy || !source.trim() || !filename.trim()} onClick={() => void commit()}>保存 cell</Button>
      </div>
    </div>
  </div>;
}

export function DemoEditorDialog({ entryId, attachmentId, onClose, onSaved }: {
  entryId: string;
  attachmentId?: string;
  onClose: () => void;
  onSaved?: (result: DemoAttachmentResponse, insert: boolean) => void;
}) {
  const { t } = useTranslation("wiki");
  const id = useId();
  const [filename, setFilename] = useState("demo.tsx");
  const [source, setSource] = useState(attachmentId ? "" : starter);
  const [previousId, setPreviousId] = useState(attachmentId);
  const [loading, setLoading] = useState(!!attachmentId);
  const [saving, setSaving] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [error, setError] = useState("");
  const [markdown, setMarkdown] = useState("");
  const [saved, setSaved] = useState<DemoAttachmentResponse>();

  useEffect(() => {
    if (!attachmentId) return;
    let active = true;
    void getWikiDemo(entryId, attachmentId).then(data => {
      if (!active) return;
      setFilename(data.attachment.filename);
      setSource(data.source);
      setMarkdown(data.markdown);
    }).catch(cause => { if (active) setError(String(cause)); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [entryId, attachmentId]);

  async function save() {
    setSaving(true);
    setError("");
    try {
      const result = await saveWikiDemo(entryId, filename.trim(), source, previousId);
      setMarkdown(result.markdown);
      setPreviousId(result.attachment.attachment_id ?? result.attachment.id);
      setSaved(result);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setSaving(false);
    }
  }

  async function exportHtml() {
    setExporting(true);
    setError("");
    try {
      const name = filename.trim().replace(/\.tsx$/i, "") || "demo";
      downloadFile(await buildDemoDocument(source, name), name + ".html", "text/html;charset=utf-8");
    } catch (cause) {
      setError(String(cause));
    } finally {
      setExporting(false);
    }
  }

  return (
    <Dialog open onOpenChange={open => {
      if (!open && !saving) { if (saved) onSaved?.(saved, false); onClose(); }
    }}>
      <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-4xl">
        <DialogHeader>
          <DialogTitle>{t(attachmentId ? "demo.edit" : "demo.create")}</DialogTitle>
          <DialogDescription>{t("demo.editorHint")}</DialogDescription>
        </DialogHeader>
        {loading ? <p role="status">{t("demo.loading")}</p> : <>
          <div className="grid gap-1.5">
            <label htmlFor={id + "-filename"} className="text-xs font-medium">{t("demo.filename")}</label>
            <input id={id + "-filename"} className="rounded border bg-background px-2 py-1" value={filename}
              onChange={event => setFilename(event.currentTarget.value)} />
            <label htmlFor={id + "-source"} className="text-xs font-medium">{t("demo.source")}</label>
            <textarea id={id + "-source"} spellCheck={false} rows={12} className="max-h-[40vh] resize-y rounded border bg-background p-2 font-mono text-xs"
              value={source} onChange={event => setSource(event.currentTarget.value)} />
          </div>
          <DemoPlayer title={t("demo.draftPreview")} loadSource={async () => source} />
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" disabled={saving || !source.trim() || !filename.trim()} onClick={() => void save()}>
              {t(previousId ? "demo.saveRevision" : "demo.save")}
            </Button>
            <Button size="sm" variant="outline" disabled={!source}
              onClick={() => downloadFile(source, filename, "text/plain;charset=utf-8")}>{t("demo.download")}</Button>
            <Button size="sm" variant="outline" disabled={!source.trim() || exporting} onClick={() => void exportHtml()}>
              {t("demo.exportHtml")}
            </Button>
            {saved && <span role="status" className="text-xs text-muted-foreground">{t("demo.saved")}</span>}
          </div>
          {markdown && <div className="space-y-1">
            <label htmlFor={id + "-reference"} className="text-xs font-medium">{t("demo.reference")}</label>
            <textarea id={id + "-reference"} rows={4} readOnly value={markdown} onFocus={event => event.currentTarget.select()}
              className="block w-full rounded border bg-background p-2 font-mono text-xs" />
            {saved && onSaved && <Button size="xs" variant="outline" onClick={() => { onSaved(saved, true); onClose(); }}>
              {t("demo.useSaved")}
            </Button>}
          </div>}
        </>}
        {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
      </DialogContent>
    </Dialog>
  );
}

export function DemoAttachment({ reference, title, onEdit }: { reference: DemoReference; title: string; onEdit?: () => void }) {
  const { t } = useTranslation("wiki");
  const [editing, setEditing] = useState(false);
  return <>
    <DemoPlayer
      title={title}
      entryId={reference.entryId}
      attachmentId={reference.attachmentId}
      loadSource={async () => (await getWikiDemo(reference.entryId, reference.attachmentId)).source}
      actions={<Button size="icon-xs" variant="ghost" aria-label={t("demo.viewSource")} title={t("demo.viewSource")}
        onClick={() => (onEdit ? onEdit() : setEditing(true))}><Code2 /></Button>} />
    {!onEdit && editing && <DemoEditorDialog {...reference} onClose={() => setEditing(false)} />}
  </>;
}

export function WikiDemoBlock({ source }: { source: string }) {
  const { t } = useTranslation("wiki");
  const reference = parseDemoBlock(source);
  if (!reference) return <p role="alert" className="text-sm text-destructive">{t("demo.invalidReference")}</p>;
  return <DemoAttachment key={reference.entryId + "/" + reference.attachmentId}
    reference={reference} title={reference.title || t("demo.defaultTitle")} />;
}
