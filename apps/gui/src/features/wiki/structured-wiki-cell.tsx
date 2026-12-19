import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { AcpCell } from "./acp-cell";
import { AgentCell } from "./agent-cell";
import { acpOf, agentOf, attachmentOf, groupOf, quizOf, type Quiz } from "./cell-kinds";
import { ImageCellEditor, ImageCellView, PlanCellContent } from "./cell-renderers";
import { DemoAttachment, DemoCellEditor } from "./demo-attachment";
import { QuizCellEditor, QuizView } from "./quiz-cell";
import type { WikiCell } from "./wiki-api";

const ExcalidrawCellEditor = lazy(() => import("./excalidraw-cell").then(module => ({ default: module.ExcalidrawCellEditor })));
const ExcalidrawCellView = lazy(() => import("./excalidraw-cell").then(module => ({ default: module.ExcalidrawCellView })));

type EditorActions = {
  cell: WikiCell;
  saving: boolean;
  onSave: (body: unknown) => Promise<boolean>;
  onCancel: () => void;
};

function GroupLabelEditor({ cell, saving, onSave, onCancel }: EditorActions) {
  const { t } = useTranslation("wiki");
  const [label, setLabel] = useState(() => groupOf(cell).label);
  return (
    <form className="space-y-2" onSubmit={async (event) => {
      event.preventDefault();
      if (await onSave({ label: label.trim() || "未命名分组" })) onCancel();
    }}>
      <Input aria-label={t("cellLibrary.groupLabel")} autoFocus value={label} onChange={(event) => setLabel(event.target.value)} />
      <div className="flex gap-2">
        <Button type="submit" disabled={saving}>{t("cellLibrary.saveBody")}</Button>
        <Button type="button" variant="outline" disabled={saving} onClick={onCancel}>{t("cellLibrary.cancelEdit")}</Button>
      </div>
    </form>
  );
}

export function StructuredWikiCell({
  cell, editingHere, saving, attachmentEntryId, isFullscreen = false, singleQuiz = false,
  onSave, onSaveQuizzes, onCancel, onStartEdit, onOpenEntry, onMissingLink,
}: EditorActions & {
  editingHere: boolean;
  attachmentEntryId: string;
  isFullscreen?: boolean;
  singleQuiz?: boolean;
  onSaveQuizzes: (quizzes: Quiz[]) => Promise<boolean>;
  onStartEdit: () => void;
  onOpenEntry: (id: string, newTab: boolean) => void;
  onMissingLink: (target: string) => void;
}) {
  const owned = attachmentOf(cell);
  const quiz = quizOf(cell);
  const agent = agentOf(cell);
  const acp = acpOf(cell);
  const demoTitle = owned?.filename.replace(/\.tsx$/i, "") || "交互演示";

  if (cell.kind === "group") {
    return editingHere ? <GroupLabelEditor cell={cell} saving={saving} onCancel={onCancel} onSave={onSave} />
      : <p className="text-sm">{groupOf(cell).label || "未命名分组"}</p>;
  }

  if (cell.kind === "plan") {
    return (
      <PlanCellContent
        cell={cell}
        editing={editingHere}
        saving={saving}
        onCancelEdit={onCancel}
        save={onSave}
        onOpenEntry={onOpenEntry}
        onMissingLink={onMissingLink}
      />
    );
  }
  if (cell.kind === "agent") {
    return (
      <AgentCell
        body={agent}
        editing={editingHere}
        saving={saving}
        fullscreen={isFullscreen}
        onStartEdit={onStartEdit}
        onCancelEdit={onCancel}
        onBind={onSave}
      />
    );
  }
  if (cell.kind === "acp") {
    return (
      <AcpCell
        body={acp}
        editing={editingHere}
        saving={saving}
        fullscreen={isFullscreen}
        onStartEdit={onStartEdit}
        onCancelEdit={onCancel}
        onBind={onSave}
      />
    );
  }
  if (cell.kind === "quiz") {
    if (editingHere) {
      return (
        <QuizCellEditor
          key={cell.id}
          initialQuiz={quiz}
          single={singleQuiz}
          saving={saving}
          onCancel={onCancel}
          onSave={onSaveQuizzes}
        />
      );
    }
    return quiz ? (
      <QuizView key={cell.id} quiz={quiz} />
    ) : (
      <p className="m-0 text-sm text-muted-foreground">{singleQuiz ? "空题目卡片" : "空题目卡片，双击粘贴或编辑 MedQuiz JSON"}</p>
    );
  }
  if (cell.kind === "image") {
    if (editingHere) {
      return (
        <ImageCellEditor
          key={cell.id}
          entryId={attachmentEntryId}
          initialBody={owned}
          saving={saving}
          onCancel={onCancel}
          onSave={async (body) => {
            const ok = await onSave(body);
            if (ok) onCancel();
            return ok;
          }}
        />
      );
    }
    return owned ? (
      <ImageCellView body={owned} />
    ) : (
      <p className="m-0 text-sm text-muted-foreground">空图片卡片，双击选择、拖拽或粘贴图片</p>
    );
  }
  if (cell.kind === "demo") {
    if (editingHere) {
      return (
        <DemoCellEditor
          key={cell.id}
          entryId={attachmentEntryId}
          attachmentId={owned?.attachment_id}
          initialFilename={owned?.filename}
          saving={saving}
          onCancel={onCancel}
          onSave={async (result) => {
            const attachmentId = result.attachment.attachment_id ?? result.attachment.id ?? "";
            const ok = await onSave({
              entry_id: attachmentEntryId,
              attachment_id: attachmentId,
              filename: result.attachment.filename,
            });
            if (ok) onCancel();
            return ok;
          }}
        />
      );
    }
    return owned ? (
      <DemoAttachment
        key={`${owned.entry_id}/${owned.attachment_id}`}
        reference={{ entryId: owned.entry_id, attachmentId: owned.attachment_id }}
        title={demoTitle}
        onEdit={() => onStartEdit()}
      />
    ) : (
      <p className="m-0 text-sm text-muted-foreground">空演示卡片，双击编写 TSX 演示源码</p>
    );
  }

  if (cell.kind === "excalidraw") {
    if (editingHere) {
      return (
        <Suspense>
          <ExcalidrawCellEditor
            key={cell.id}
            entryId={attachmentEntryId}
            attachmentId={owned?.attachment_id}
            initialFilename={owned?.filename}
            saving={saving}
            onCancel={onCancel}
            onSave={async (result) => {
              const attachmentId = result.attachment.attachment_id ?? result.attachment.id ?? "";
              const ok = await onSave({
                entry_id: attachmentEntryId,
                attachment_id: attachmentId,
                filename: result.attachment.filename,
              });
              if (ok) onCancel();
              return ok;
            }}
          />
        </Suspense>
      );
    }
    return owned ? (
      <Suspense>
        <ExcalidrawCellView
          key={`${owned.entry_id}/${owned.attachment_id}`}
          body={owned}
          onEdit={() => onStartEdit()}
        />
      </Suspense>
    ) : (
      <p className="m-0 text-sm text-muted-foreground" data-wiki-excalidraw-empty="">空绘图卡片，双击开始绘制</p>
    );
  }

  return null;
}
