import { useWikiDocument } from "./wiki-document";
/**
 * Wiki editing shell: title, metadata in the scrolling document body,
 * Vditor, and a dirty-guarded exit back to reading mode.
 */
import { Loader2 } from "lucide-react";
import { useCallback, useState, type ReactNode } from "react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { newId } from "@/lib/utils";
import { VditorEditor } from "./vditor-editor";
import { ModeSwitch, type WikiMode } from "./reading-view";
import { GatewayHttpError } from "@/gateway";
import { formatTime, getEntry, putEntryContent, updateEntryMeta } from "./wiki-api";
import type { WikiEntry } from "./wiki-types";

export function EditorView({
  entry: initialEntry,
  navigation,
  onModeChange,
  onSaved,
}: {
  entry: WikiEntry;
  navigation?: ReactNode;
  onModeChange: (mode: WikiMode) => void;
  onSaved: (entry: WikiEntry, stayEditing: boolean) => void;
}) {
  const { title, alias, tags, content, saving, pendingImages, entry, remote, model } = useWikiDocument(initialEntry);
  const setTitle = (title: string) => model.update({ title });
  const setAlias = (alias: string) => model.update({ alias });
  const setTags = (tags: string) => model.update({ tags });
  const setContent = (content: string) => model.update({ content });
  const setSaving = (saving: boolean) => model.update({ saving });
  const [uploadSource] = useState(newId);
  const { t } = useTranslation("wiki");
  const setUploading = useCallback((pending: boolean) => model.setUploading(uploadSource, pending), [model, uploadSource]);
  const uploading = pendingImages > 0;

  const split = (value: string) =>
    value.split(",").map((item) => item.trim()).filter(Boolean);

  const dirty =
    title !== entry.title ||
    alias !== entry.alias.join(", ") ||
    tags !== entry.tags.join(", ") ||
    content !== entry.content;

  async function save() {
    if (model.state.saving || model.state.pendingImages > 0) return;
    const { title, alias, tags, content, entry } = model.state;
    const trimmed = title.trim();
    if (!trimmed) {
      toast.error(t("editor.titleEmpty"));
      return;
    }
    // 乐观并发基线:保存期间继续输入不改它;响应回来后 accept 换成新基线。
    const expectedMtime = entry.mtime;
    setSaving(true);
    try {
      const aliasList = split(alias);
      const tagList = split(tags);
      let latest = entry;
      let renamedCount = 0;
      if (
        trimmed !== entry.title ||
        aliasList.join(",") !== entry.alias.join(",") ||
        tagList.join(",") !== entry.tags.join(",")
      ) {
        const meta = await updateEntryMeta(entry.id, {
          new_title: trimmed !== entry.title ? trimmed : undefined,
          alias: aliasList,
          tags: tagList,
          expected_mtime: expectedMtime,
        });
        latest = meta.entry;
        renamedCount = meta.renamed_count;
      }
      if (content !== entry.content) {
        // 只改正文时基线还是旧词条;改了元数据则接上一步返回的新 mtime。
        const stored = await putEntryContent(
          entry.id,
          content,
          latest === entry ? expectedMtime : latest.mtime,
        );
        latest = { ...latest, mtime: stored.mtime };
      }
      const saved = { ...latest, title: trimmed, alias: aliasList, tags: tagList, content };
      model.accept(saved, { title, alias, tags, content });
      onSaved(saved, model.dirty || model.state.pendingImages > 0);
      toast.success(renamedCount > 0 ? `${t("editor.saved")} (${renamedCount})` : t("editor.saved"));
    } catch (error) {
      toast.error((error as Error).message);
      if (error instanceof GatewayHttpError && error.status === 409) {
        // Someone else wrote this entry. Surface the newer copy so the
        // conflict is visible here, not only in the toast.
        const fresh = await getEntry(entry.id).catch(() => null);
        if (fresh) model.sync(fresh);
      }
    } finally {
      setSaving(false);
    }
  }

  const requestDone = () => {
    if (dirty && !window.confirm(t("editor.confirmBack"))) return;
    if (dirty || remote) model.discard();
    onModeChange("read");
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden" onKeyDown={event => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
        event.preventDefault(); event.stopPropagation();
        if (!saving) void save();
      }
    }}>
      <div className="shrink-0 border-b px-2 py-1.5">
        {/* min-w-0: 行是网格/flex 布局的子项,长标题 input 的固有宽度
            会把保存按钮挤出视口(移动端实测)。 */}
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          {navigation}
          <input
            id="wiki-title"
            value={title}
            placeholder={t("editor.titlePlaceholder")}
            spellCheck={false}
            className="min-w-0 flex-1 bg-transparent text-[15px] leading-6 font-semibold outline-none placeholder:text-sm placeholder:font-normal placeholder:text-muted-foreground"
            onChange={(event) => setTitle(event.target.value)}
          />
          {dirty ? (
            <Badge variant="outline" className="shrink-0 border-amber-500/40 text-[10px] text-amber-400">
              {t("editor.unsaved")}
            </Badge>
          ) : null}
          {remote ? (
            <>
              <Badge
                variant="outline"
                className="shrink-0 border-sky-500/40 text-[10px] text-sky-400"
                title={dirty
                  ? "此词条已被其他来源更新。保存会被拒绝,请先对照最新版本。"
                  : "此词条已被其他来源更新。"}
              >
                有新版本
              </Badge>
              <Button
                size="sm"
                variant="ghost"
                className="h-6 px-2 text-xs"
                disabled={saving}
                title={dirty ? "放弃当前草稿并载入最新版本" : "载入最新版本"}
                onClick={() => {
                  if (dirty && !window.confirm("放弃当前未保存的修改,载入最新版本?")) return;
                  model.loadRemote();
                }}
              >
                载入最新
              </Button>
            </>
          ) : null}
          <ModeSwitch
            mode="edit"
            onChange={(mode) => {
              if (mode === "read") requestDone();
            }}
          />
          <Button
            size="sm"
            onClick={() => void save()}
            disabled={saving || uploading || !title.trim()}
            title={t("editor.saveTitle")}
          >
            {saving ? <Loader2 className="h-4 w-4 animate-spin" /> : null} {t("editor.save")}
          </Button>
        </div>
      </div>
      <VditorEditor
        key={entry.id}
        entryId={entry.id}
        initialContent={content}
        getContent={() => model.state.content}
        onChange={setContent}
        onUploadsChange={setUploading}
        header={
          /* Obsidian-style properties card at the top of the note body,
             mirroring the reading view; alias/tags are editable here. */
          <div className="wiki-properties wiki-properties--edit mx-auto mb-4 max-w-3xl text-xs">
            <div className="wiki-properties-row">
              <span className="wiki-properties-key">aliases</span>
              <Input
                id="wiki-alias"
                className="h-6 border-0 bg-transparent px-1 text-[13px] shadow-none focus-visible:ring-0"
                placeholder={t("editor.aliasPlaceholder")}
                value={alias}
                onChange={(event) => setAlias(event.target.value)}
              />
            </div>
            <div className="wiki-properties-row">
              <span className="wiki-properties-key">tags</span>
              <Input
                id="wiki-tags"
                className="h-6 border-0 bg-transparent px-1 text-[13px] shadow-none focus-visible:ring-0"
                placeholder={t("editor.tagsPlaceholder")}
                value={tags}
                onChange={(event) => setTags(event.target.value)}
              />
            </div>
            <div className="wiki-properties-row">
              <span className="wiki-properties-key">created</span>
              <span className="text-muted-foreground">{formatTime(entry.ctime)}</span>
            </div>
            <div className="wiki-properties-row">
              <span className="wiki-properties-key">modified</span>
              <span className="text-muted-foreground">{formatTime(entry.mtime)}</span>
            </div>
          </div>
        }
      />
    </div>
  );
}
