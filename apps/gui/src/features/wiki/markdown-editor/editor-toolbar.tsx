import { useEffect, useRef, useState } from "react";
import {
  Bold,
  Code,
  Code2,
  Heading,
  ImagePlus,
  Italic,
  Link2,
  List,
  ListChecks,
  ListOrdered,
  ListTree,
  PenLine,
  Quote,
  Redo2,
  Strikethrough,
  Table,
  Undo2,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import type { EditorView } from "@codemirror/view";
import {
  insertCodeBlock,
  insertLink,
  insertTable,
  runRedo,
  runUndo,
  setHeadingLevel,
  toggleInlineWrap,
  toggleLinePrefix,
  toggleOrderedList,
} from "./editor-commands";
import type { EditingMode } from "./types";

const editingModes = [
  { value: "sv" as const, labelKey: "vditor.modeSource", Icon: Code },
  { value: "ir" as const, labelKey: "vditor.modeIr", Icon: PenLine },
];

export function EditorToolbar({
  viewRef,
  editingMode,
  outlineOpen,
  ready,
  onSwitchMode,
  onToggleOutline,
  onUploadFiles,
}: {
  viewRef: React.RefObject<EditorView | null>;
  editingMode: EditingMode;
  outlineOpen: boolean;
  ready: boolean;
  onSwitchMode: (mode: EditingMode) => void;
  onToggleOutline: () => void;
  onUploadFiles: (files: File[]) => void;
}) {
  const { t } = useTranslation("wiki");
  const [headingOpen, setHeadingOpen] = useState(false);
  const headingRef = useRef<HTMLDivElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!headingOpen) return;
    const onPointerDown = (event: MouseEvent) => {
      if (headingRef.current && !headingRef.current.contains(event.target as Node)) {
        setHeadingOpen(false);
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    return () => window.removeEventListener("mousedown", onPointerDown);
  }, [headingOpen]);

  const run = (fn: (view: EditorView) => void) => {
    const view = viewRef.current;
    if (view) fn(view);
  };

  const currentMode = editingModes.find((m) => m.value === editingMode) ?? editingModes[1];
  const nextMode = editingModes[(editingModes.indexOf(currentMode) + 1) % editingModes.length];

  const btnCls = "wiki-editor-tool-btn shrink-0 max-md:min-h-[34px] max-md:min-w-[34px]";
  const sep = <span className="wiki-editor-tool-sep shrink-0" aria-hidden="true" />;

  return (
    <div
      className="wiki-editor-toolbar max-md:flex-nowrap max-md:overflow-x-auto max-md:py-1"
      role="toolbar"
      aria-label="Markdown 工具栏"
    >
      <div className="relative" ref={headingRef}>
        <button
          type="button"
          className={`${btnCls}${headingOpen ? " is-active" : ""}`}
          title="标题"
          aria-label="标题"
          aria-expanded={headingOpen}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => setHeadingOpen((v) => !v)}
        >
          <Heading className="size-3.5" />
        </button>
        {headingOpen && (
          <div className="wiki-editor-heading-menu" role="menu">
            {[1, 2, 3, 4, 5, 6].map((level) => (
              <button
                key={level}
                type="button"
                role="menuitem"
                className="wiki-editor-heading-item"
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => {
                  setHeadingOpen(false);
                  run((v) => setHeadingLevel(v, level));
                }}
              >
                <span className="font-mono text-[10px] text-muted-foreground">H{level}</span>
                <span style={{ fontSize: `${Math.max(11, 16 - level)}px`, fontWeight: 600 }}>
                  标题 {level}
                </span>
              </button>
            ))}
          </div>
        )}
      </div>

      <button
        type="button"
        className={btnCls}
        title="粗体 (Ctrl+B)"
        aria-label="粗体"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => toggleInlineWrap(v, "**", "粗体"))}
      >
        <Bold className="size-3.5" />
      </button>
      <button
        type="button"
        className={btnCls}
        title="斜体 (Ctrl+I)"
        aria-label="斜体"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => toggleInlineWrap(v, "*", "斜体"))}
      >
        <Italic className="size-3.5" />
      </button>
      <button
        type="button"
        className={btnCls}
        title="删除线 (Ctrl+Shift+X)"
        aria-label="删除线"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => toggleInlineWrap(v, "~~", "删除线"))}
      >
        <Strikethrough className="size-3.5" />
      </button>

      {sep}

      <button
        type="button"
        className={btnCls}
        title="无序列表"
        aria-label="无序列表"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => toggleLinePrefix(v, "- "))}
      >
        <List className="size-3.5" />
      </button>
      <button
        type="button"
        className={btnCls}
        title="有序列表"
        aria-label="有序列表"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => toggleOrderedList(v))}
      >
        <ListOrdered className="size-3.5" />
      </button>
      <button
        type="button"
        className={btnCls}
        title="任务列表"
        aria-label="任务列表"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => toggleLinePrefix(v, "- [ ] "))}
      >
        <ListChecks className="size-3.5" />
      </button>
      <button
        type="button"
        className={btnCls}
        title="引用"
        aria-label="引用"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => toggleLinePrefix(v, "> "))}
      >
        <Quote className="size-3.5" />
      </button>

      {sep}

      <button
        type="button"
        className={btnCls}
        title="代码块"
        aria-label="代码块"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => insertCodeBlock(v))}
      >
        <Code2 className="size-3.5" />
      </button>
      <button
        type="button"
        className={btnCls}
        title="行内代码 (Ctrl+E)"
        aria-label="行内代码"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => toggleInlineWrap(v, "`", "code"))}
      >
        <Code className="size-3.5" />
      </button>
      <button
        type="button"
        className={btnCls}
        title="链接 (Ctrl+K)"
        aria-label="链接"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => insertLink(v))}
      >
        <Link2 className="size-3.5" />
      </button>
      <button
        type="button"
        className={btnCls}
        title="上传图片"
        aria-label="上传图片"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => fileInputRef.current?.click()}
      >
        <ImagePlus className="size-3.5" />
      </button>
      <input
        ref={fileInputRef}
        type="file"
        accept="image/*"
        multiple
        className="hidden"
        tabIndex={-1}
        onChange={(event) => {
          const files = Array.from(event.target.files ?? []);
          event.target.value = "";
          if (files.length) onUploadFiles(files);
        }}
      />
      <button
        type="button"
        className={btnCls}
        title="插入表格"
        aria-label="插入表格"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => insertTable(v))}
      >
        <Table className="size-3.5" />
      </button>

      {sep}

      <button
        type="button"
        className={btnCls}
        title="撤销 (Ctrl+Z)"
        aria-label="撤销"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => runUndo(v))}
      >
        <Undo2 className="size-3.5" />
      </button>
      <button
        type="button"
        className={btnCls}
        title="重做 (Ctrl+Y)"
        aria-label="重做"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => run((v) => runRedo(v))}
      >
        <Redo2 className="size-3.5" />
      </button>

      {sep}

      <button
        type="button"
        className={`${btnCls}${outlineOpen ? " is-active" : ""}`}
        title="大纲"
        aria-label="大纲"
        aria-pressed={outlineOpen}
        onMouseDown={(e) => e.preventDefault()}
        onClick={onToggleOutline}
      >
        <ListTree className="size-3.5" />
      </button>

      <div className="wiki-editor-modes">
        <button
          type="button"
          data-wiki-mode={editingMode}
          data-wiki-mode-next={nextMode.value}
          aria-label={t("vditor.modesAria")}
          title={t("vditor.switchModeTo", { mode: t(nextMode.labelKey) })}
          disabled={!ready}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onSwitchMode(nextMode.value)}
        >
          <currentMode.Icon className="wiki-editor-modes-icon" />
          <span className="sr-only">{t(currentMode.labelKey)}</span>
        </button>
      </div>
    </div>
  );
}
