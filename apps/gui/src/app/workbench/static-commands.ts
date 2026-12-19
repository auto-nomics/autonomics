/**
 * Static shell commands: depend only on the workbench store and the theme
 * module, so they register once at module load. Runtime-dependent commands
 * are registered by the shell (owner "shell-runtime") instead.
 */

import i18n from "@/i18n";
import { openCurrentSelectionAssistant } from "@/features/context";
import { createWikiEntry } from "@/features/wiki";
import { cycleThemeMode } from "@/lib/theme";
import { openPalette, registerCommands } from "./command-registry";
import { toggleActiveEditorSidebar } from "./sidebar-toggle-registry";
import {
  activateEditorById,
  allGroups,
  closeEditor,
  closeSplit,
  getGroup,
  getWorkbenchState,
  openAgentEditor,
  openConfigEditor,
  openEditor,
  patchEditorParams,
  setPanelTab,
  splitEditor,
  togglePanel,
} from "./workbench-store";

function registerShellCommands(): void {
  registerCommands("shell", [
    ...(window.autonomicsBrowser ? [{
      id: "workbench.open-browser",
      title: "Open Browser",
      category: "go" as const,
      keywords: "browser chromium 浏览器 网页",
      run: () => { openEditor({ kind: "browser" }); },
    }] : []),
    { id: "workbench.quick-open", title: i18n.t("workbench:commands.quickOpen"), category: "view", keywords: "quick open switcher palette search find ctrl k 快速切换 命令面板 搜索 检索", shortcut: "Ctrl + K", run: () => openPalette("all") },
    { id: "workbench.open-command-palette", title: i18n.t("workbench:commands.openCommandPalette"), category: "view", keywords: "命令面板 commands action", shortcut: "Ctrl + Shift + P", run: () => openPalette("commands") },
    { id: "workbench.selection-ask", title: i18n.t("context:assistant.modeAsk"), category: "view", keywords: "selection ACP 提问", run: () => openCurrentSelectionAssistant("ask") },
    { id: "workbench.selection-rewrite", title: i18n.t("context:assistant.modeRewrite"), category: "view", keywords: "selection ACP diff 改写", run: () => openCurrentSelectionAssistant("rewrite") },
    { id: "workbench.wiki-search", title: i18n.t("workbench:commands.wikiSearch"), category: "go", keywords: "search find fulltext wiki tags 检索 搜索 全文 知识库", run: () => openPalette("wiki") },
    { id: "workbench.agent-search", title: i18n.t("workbench:commands.agentSearch"), category: "go", keywords: "search find agent resume chat identity 检索 搜索 智能体 对话", run: () => openPalette("agents") },
    { id: "workbench.literature-search", title: i18n.t("workbench:commands.literatureSearch"), category: "go", keywords: "search find literature library articles papers citekey 检索 搜索 文献 文献库 论文", run: () => openPalette("literature") },
    { id: "workbench.toggle-sidebar", title: i18n.t("workbench:commands.toggleSidebar"), category: "view", keywords: "ctrl b sidebar visibility", shortcut: "Ctrl + B", run: () => { toggleActiveEditorSidebar(); } },
    { id: "workbench.toggle-panel", title: i18n.t("workbench:commands.togglePanel"), category: "view", keywords: "ctrl j output events notices", shortcut: "Ctrl + J", run: togglePanel },
    { id: "workbench.panel-events", title: i18n.t("workbench:commands.panelEvents"), category: "view", keywords: "events log frames", run: () => { setPanelTab("events"); } },
    { id: "workbench.panel-notices", title: i18n.t("workbench:commands.panelNotices"), category: "view", keywords: "notifications notices", run: () => { setPanelTab("notices"); } },
    { id: "workbench.split-editor", title: i18n.t("workbench:commands.splitEditor"), category: "view", keywords: "split right group", run: () => splitEditor() },
    { id: "workbench.close-split", title: i18n.t("workbench:commands.closeSplit"), category: "view", keywords: "close split group", run: () => closeSplit() },
    // Every close path goes through the store's leave guard.
    {
      id: "workbench.close-editor",
      title: i18n.t("workbench:commands.closeEditor"),
      category: "view",
      keywords: "close tab",
      run: () => {
        const current = getWorkbenchState();
        const group = getGroup(current.groups, current.groups.active);
        const id = group?.activeId;
        if (id) closeEditor(id);
      },
    },
    { id: "workbench.open-bibliography", title: i18n.t("workbench:commands.openBibliography"), category: "go", keywords: "papers library collections literature", run: () => openBibliographyEditor("library") },
    { id: "workbench.open-wiki", title: i18n.t("workbench:commands.openWiki"), category: "go", keywords: "wiki knowledge entries", run: () => { openEditor({ kind: "wiki" }); } },
    { id: "wiki.new-entry", title: i18n.t("workbench:commands.newWikiEntry"), category: "go", keywords: "wiki new entry create note page knowledge 词条 新建 创建 笔记 知识库", run: () => { void createWikiEntry(); } },
    { id: "workbench.open-wiki-graph", title: i18n.t("workbench:commands.openWikiGraph"), category: "go", keywords: "wiki graph 知识图谱 关系", run: () => { openEditor({ kind: "wiki-graph" }); } },
    { id: "workbench.open-agents", title: i18n.t("workbench:commands.openAgents"), category: "go", keywords: "agents overview chat", run: () => { openEditor({ kind: "agents" }); } },
    { id: "workbench.open-acp", title: i18n.t("workbench:commands.openAcp"), category: "go", keywords: "acp external harness sessions claude codex dsh", run: () => { openEditor({ kind: "acp" }); } },
    { id: "workbench.open-datalake", title: i18n.t("workbench:views.datalake"), category: "go", keywords: "data lake datalake assets replicas hpc ssh rsync 数据湖 数据资产 集群", run: () => { openEditor({ kind: "datalake" }); } },
    { id: "workbench.open-acp-harnesses", title: i18n.t("workbench:commands.openAcpHarnesses"), category: "go", keywords: "acp harness config probe claude-agent-acp codex dsh", run: () => openConfigEditor("acp") },
    { id: "workbench.open-config", title: i18n.t("workbench:commands.openConfig"), category: "go", keywords: "config model provider acp harness preferences", run: () => openEditor({ kind: "config" }) },
    { id: "workbench.cycle-theme", title: i18n.t("workbench:commands.cycleTheme"), category: "view", keywords: "light dark system theme", run: () => { cycleThemeMode(); } },
  ]);
}

registerShellCommands();
// Re-register on language change so palette titles follow the active locale.
i18n.on("languageChanged", registerShellCommands);

/** Opens (or refocuses) the bibliography editor on the given workspace view. */
export function openBibliographyEditor(workspace = "library"): void {
  openEditor({ kind: "bibliography", params: { workspace } });
}

/** Opens the bibliography library and selects the given record's entry.
 *  Reuses the existing library tab instead of spawning one per article.
 *  A per-invocation nonce makes repeat clicks re-run the focus. */
let bibFocusSeq = 0;
export function openBibliographyRecordEditor(articleId: string): void {
  const focusNonce = ++bibFocusSeq;
  const existing = allGroups(getWorkbenchState().groups)
    .flatMap(([, group]) => group.editors)
    .find(
      (editor) =>
        editor.kind === "bibliography" && String(editor.params.workspace ?? "library") === "library",
    );
  if (existing) {
    patchEditorParams(existing.id, { workspace: "library", articleId, focusNonce });
    activateEditorById(existing.id);
  } else {
    openEditor({ kind: "bibliography", params: { workspace: "library", articleId, focusNonce } });
  }
}

/** Opens (or focuses) the agent's editor tab — the unified chat window. */
export function openAgentTab(path: string): void {
  if (path) openAgentEditor(path);
}
