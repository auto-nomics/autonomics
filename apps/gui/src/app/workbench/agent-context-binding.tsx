import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { FileText, Link2, MousePointer2, TextSelect, Unlink } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList } from "@/components/ui/command";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { DraftAttachmentChip, type ContextResource } from "@/features/context";
import { editorKind } from "./editor-registry";
import { clearEditorSelection, getEditorSelections, useEditorSelections, type EditorTextSelection } from "./editor-selection";
import { allGroups, getWorkbenchState, useWorkbenchState } from "./workbench-store";

/** The host owns one binding per agent, including before its first session.
 * Resolve the document again on send: document models may change independently
 * of the workbench layout and must never be captured in a stale render. */
export function useAgentContextBinding() {
  const { t } = useTranslation("workbench");
  const workbench = useWorkbenchState();
  const [mode, setMode] = useState("");
  const [pickerOpen, setPickerOpen] = useState(false);
  const [previewOpen, setPreviewOpen] = useState(false);
  const [previewSelection, setPreviewSelection] = useState<EditorTextSelection | null>(null);
  const trackedSelections = useEditorSelections();
  const candidates = allGroups(workbench.groups).flatMap(([, group]) => group.editors)
    .filter(editor => Boolean(editorKind(editor.kind)?.agentContext));

  useEffect(() => {
    if (mode && mode !== "$follow" && !candidates.some(editor => editor.id === mode)) setMode("");
  }, [mode, workbench.groups]);

  const getResource = (): ContextResource | null => {
    const current = getWorkbenchState();
    const id = mode === "$follow" ? current.lastContextEditorId : mode;
    const editor = allGroups(current.groups).flatMap(([, group]) => group.editors).find(editor => editor.id === id);
    const kind = editor && editorKind(editor.kind);
    const snapshot = editor && kind?.agentContext?.(editor);
    if (!editor || !kind || !snapshot) return null;
    return {
      kind: "editor", id: editor.id, title: kind.title(editor), source: editor.id,
      scope: typeof snapshot.scope === "string" ? snapshot.scope : "文档当前状态（每次发送时更新）",
      revision: String(current.revision), content: JSON.stringify(snapshot, null, 2),
    };
  };
  const getSelectionResources = (): ContextResource[] =>
    getEditorSelections()
      .filter((selection) => selection.text.trim().length > 0)
      .map((selection) => ({
        kind: "evidence",
        id: `selection:${selection.editorId}:${selection.updatedAt}`,
        title: t("reader.selectionTitle", { title: selection.editorTitle }),
        source: selection.editorId,
        scope: t("contextBinding.selectionScope"),
        content: selection.text,
      }));
  const resource = getResource();
  const label = mode === "$follow" ? t("contextBinding.followLabel", { title: resource?.title ?? t("contextBinding.noDoc") }) : resource?.title ?? "";
  const choose = (value: string) => { setMode(value); setPickerOpen(false); };

  const control = <div data-agent-context-binding="">
    <Button
      size="icon-xs"
      variant="ghost"
      aria-label={t("contextBinding.bindAria")}
      title={mode ? t("contextBinding.changeTitle", { label }) : t("contextBinding.pickTitle")}
      onClick={() => setPickerOpen(true)}
    >
      {mode === "$follow" ? <MousePointer2 /> : <Link2 />}
    </Button>
    <Dialog open={pickerOpen} onOpenChange={setPickerOpen}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("contextBinding.dialogTitle")}</DialogTitle>
          <DialogDescription>{t("contextBinding.dialogDescription")}</DialogDescription>
        </DialogHeader>
        <Command>
          <CommandInput placeholder={t("contextBinding.searchPlaceholder")} />
          <CommandList>
            <CommandEmpty>{t("contextBinding.empty")}</CommandEmpty>
            <CommandGroup heading={t("contextBinding.modeHeading")}>
              <CommandItem value={t("contextBinding.unbind")} data-checked={!mode} onSelect={() => choose("")}><Unlink /><span>{t("contextBinding.unbind")}</span></CommandItem>
              <CommandItem value={t("contextBinding.follow")} data-checked={mode === "$follow"} onSelect={() => choose("$follow")}>
                <MousePointer2 /><div className="flex min-w-0 flex-1 flex-col gap-0.5"><span>{t("contextBinding.follow")}</span><span className="truncate text-xs text-muted-foreground">{resource && mode === "$follow" ? resource.title : t("contextBinding.followDesc")}</span></div>
              </CommandItem>
            </CommandGroup>
            <CommandGroup heading={t("contextBinding.pinHeading")}>
              {candidates.map(editor => {
                const kind = editorKind(editor.kind)!;
                const Icon = kind.icon?.(editor) ?? FileText;
                return <CommandItem key={editor.id} value={`${kind.title(editor)} ${editor.id}`} data-checked={mode === editor.id} onSelect={() => choose(editor.id)}>
                  <Icon /><span className="min-w-0 flex-1 truncate">{kind.title(editor)}</span>
                </CommandItem>;
              })}
              {!candidates.length && <p className="px-2 py-3 text-xs text-muted-foreground">{t("contextBinding.candidatesEmpty")}</p>}
            </CommandGroup>
          </CommandList>
        </Command>
      </DialogContent>
    </Dialog>
  </div>;

  const attachments = mode || trackedSelections.length ? (
    <div className="contents" data-agent-context-binding="">
      {mode && (
        <DraftAttachmentChip
          icon={mode === "$follow" ? <MousePointer2 className="size-3 shrink-0" /> : <Link2 className="size-3 shrink-0" />}
          previewLabel={t("contextBinding.previewAria")}
          previewTitle={t("contextBinding.previewTitle")}
          removeLabel={t("contextBinding.unbindAria")}
          onPreview={resource ? () => setPreviewOpen(true) : undefined}
          onRemove={() => { setMode(""); setPreviewOpen(false); }}
        >
          {label}
        </DraftAttachmentChip>
      )}
      {trackedSelections.map(selection => (
        <DraftAttachmentChip
          key={selection.editorId}
          icon={<TextSelect className="size-3 shrink-0" />}
          previewLabel={t("contextBinding.selectionPreviewAria")}
          previewTitle={t("contextBinding.selectionChipTitle", { title: selection.editorTitle, count: selection.text.length })}
          removeLabel={t("contextBinding.clearSelectionAria")}
          onPreview={() => setPreviewSelection(selection)}
          onRemove={() => clearEditorSelection(selection.editorId)}
        >
          {t("contextBinding.selectionChip", { title: selection.editorTitle, count: selection.text.length })}
        </DraftAttachmentChip>
      ))}
      <Dialog open={previewOpen && Boolean(resource)} onOpenChange={setPreviewOpen}>
        <DialogContent className="max-h-[80dvh] overflow-y-auto sm:max-w-2xl">
          <DialogHeader><DialogTitle>{resource?.title}</DialogTitle><DialogDescription>{resource?.scope}</DialogDescription></DialogHeader>
          <pre className="whitespace-pre-wrap break-words text-xs">{resource?.content}</pre>
        </DialogContent>
      </Dialog>
      <Dialog open={Boolean(previewSelection)} onOpenChange={(open) => { if (!open) setPreviewSelection(null); }}>
        <DialogContent className="max-h-[80dvh] overflow-y-auto sm:max-w-2xl">
          <DialogHeader>
            <DialogTitle>{previewSelection ? t("reader.selectionTitle", { title: previewSelection.editorTitle }) : ""}</DialogTitle>
            <DialogDescription>{t("contextBinding.selectionScope")}</DialogDescription>
          </DialogHeader>
          <pre className="whitespace-pre-wrap break-words text-xs">{previewSelection?.text}</pre>
        </DialogContent>
      </Dialog>
    </div>
  ) : null;
  return { control, attachments, getResource, getSelectionResources };
}
