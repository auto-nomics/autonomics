import {
  Facet,
  StateField,
  type EditorState,
  type Extension,
  type Range,
} from "@codemirror/state";
import { Decoration, EditorView, WidgetType, type DecorationSet } from "@codemirror/view";

export type SlashCommandKind = "command" | "skill";

export type SlashCommandItem = {
  /** Canonical command or skill name (e.g. "compact", "review", "skill:probe"). */
  name: string;
  /** Visual group: "command" (slash commands) or "skill" (agent skills). */
  kind?: SlashCommandKind;
  /** Invocation prefix: "/" (default) or "$" (Codex). */
  invokePrefix?: string;
  /** Token following `invokePrefix` (defaults to `name`). */
  invokeName?: string;
  /** Short one-line description shown beside the command. */
  description?: string | null;
  /** Argument placeholder hint (e.g. "<file>" or "instructions for the skill"). */
  inputHint?: string | null;
  /** True for harness built-in commands (ranked ahead of ties). */
  builtin?: boolean;
  /** Optional local client-side handler. When omitted, the command text is sent
   *  to the active backend/harness as a prompt. */
  onRun?: (args: string) => void | Promise<void>;
};

export type ActiveSlashCommandQuery = {
  /** Index of the leading `/` or `$` trigger character. */
  start: number;
  /** Current caret index. */
  end: number;
  /** Trigger character (`/` or `$`). */
  prefix: "/" | "$";
  /** Text typed after the trigger character (no whitespace or `/`). */
  query: string;
  /** True when only whitespace precedes `start` in the composer. */
  atStart: boolean;
};

export function slashCommandInvokePrefix(command: SlashCommandItem): "/" | "$" {
  return command.invokePrefix === "$" ? "$" : "/";
}

export function slashCommandInvokeName(command: SlashCommandItem): string {
  return command.invokeName?.trim() || command.name;
}

export function formatSlashInvocation(command: SlashCommandItem): string {
  return `${slashCommandInvokePrefix(command)}${slashCommandInvokeName(command)}`;
}

/** Check whether `pos` sits inside a fenced code block or inline backtick span. */
function isInsideCode(text: string, pos: number): boolean {
  const lines = text.slice(0, pos).split("\n");
  let fenceChar = "";
  let fenceLen = 0;
  for (let i = 0; i < lines.length - 1; i++) {
    const match = /^\s*(`{3,}|~{3,})/.exec(lines[i]);
    if (!match) continue;
    const marker = match[1];
    if (!fenceChar) {
      fenceChar = marker[0];
      fenceLen = marker.length;
    } else if (
      marker[0] === fenceChar &&
      marker.length >= fenceLen &&
      /^\s*$/.test(lines[i].slice(match[0].length))
    ) {
      fenceChar = "";
      fenceLen = 0;
    }
  }
  if (fenceChar) return true;
  const currentLine = lines[lines.length - 1];
  if (/^\s*(`{3,}|~{3,})/.test(currentLine)) return true;
  let ticks = 0;
  for (let i = 0; i < currentLine.length; i++) {
    if (currentLine[i] === "\\" && currentLine[i + 1] === "`") {
      i++;
      continue;
    }
    if (currentLine[i] === "`") ticks++;
  }
  return ticks % 2 === 1;
}

/**
 * Detect an active `/` (or Codex `$`) slash command token immediately before a
 * collapsed caret, modeled on Orca's native-chat picker trigger rules:
 * - Trigger must sit at the start of the prompt or right after whitespace.
 * - Rejects paths (`/usr/bin`), double slashes (`//`), or tokens containing whitespace.
 * - Closes automatically once a space is typed after the command name.
 */
export function findActiveSlashCommandQuery(
  value: string,
  selectionStart: number,
  selectionEnd: number,
  options: { allowDollar?: boolean } = {},
): ActiveSlashCommandQuery | null {
  if (selectionStart !== selectionEnd) return null;
  const pos = selectionStart;
  if (pos === 0 || isInsideCode(value, pos)) return null;

  // Walk backward to the start of the current whitespace-delimited token.
  let tokenStart = pos;
  while (tokenStart > 0 && !/\s/.test(value[tokenStart - 1])) {
    tokenStart--;
  }
  if (tokenStart === pos) return null;

  const trigger = value[tokenStart];
  if (trigger !== "/" && !(trigger === "$" && options.allowDollar)) return null;

  const query = value.slice(tokenStart + 1, pos);
  // Reject `//`, `/path/to/file`, or `$100` numeric currency amounts.
  if (query.includes("/") || (trigger === "$" && /^\d/.test(query))) return null;

  // Ensure the token ends at whitespace or end-of-document (don't trigger mid-word like `/fo|o/bar`).
  const nextChar = value[pos];
  if (nextChar && !/\s/.test(nextChar)) {
    // Allow if caret is editing inside a single command token without slashes.
    let tokenEnd = pos;
    while (tokenEnd < value.length && !/\s/.test(value[tokenEnd])) {
      if (value[tokenEnd] === "/") return null;
      tokenEnd++;
    }
  }

  const atStart = value.slice(0, tokenStart).trim().length === 0;
  return {
    start: tokenStart,
    end: pos,
    prefix: trigger,
    query,
    atStart,
  };
}

export type SlashCommandGroup = {
  kind: SlashCommandKind;
  items: SlashCommandItem[];
};

function rankSlashMatch(command: SlashCommandItem, queryLower: string): number {
  if (!queryLower) return 0;
  const nameLower = command.name.toLowerCase();
  const invokeLower = slashCommandInvokeName(command).toLowerCase();
  const bareLower = invokeLower.startsWith("skill:") ? invokeLower.slice("skill:".length) : invokeLower;

  if (nameLower === queryLower || invokeLower === queryLower || bareLower === queryLower) return 0;
  if (
    nameLower.startsWith(queryLower) ||
    invokeLower.startsWith(queryLower) ||
    bareLower.startsWith(queryLower)
  ) {
    return 1;
  }
  if (nameLower.includes(queryLower) || invokeLower.includes(queryLower)) return 2;
  if (command.description?.toLowerCase().includes(queryLower)) return 3;
  return -1;
}

/**
 * Filter and rank slash commands & skills with Orca-style exact-match priority:
 * exact name matches always win over prefix/substring matches, grouped cleanly
 * into Commands and Skills with the best-matching group placed first.
 */
export function filterAndGroupSlashCommands(
  commands: SlashCommandItem[],
  active: ActiveSlashCommandQuery,
  limit = 24,
): { groups: SlashCommandGroup[]; flat: SlashCommandItem[] } {
  const queryLower = active.query.trim().toLowerCase();
  const scored: Array<{ command: SlashCommandItem; rank: number; index: number }> = [];

  for (let i = 0; i < commands.length; i++) {
    const command = commands[i];
    const expectedPrefix = slashCommandInvokePrefix(command);
    if (active.prefix === "$" && expectedPrefix !== "$") continue;
    // Mid-prompt `/` only surfaces harness-executable commands/skills (not client-only UI actions).
    if (!active.atStart && command.onRun) continue;
    const rank = rankSlashMatch(command, queryLower);
    if (rank < 0) continue;
    scored.push({ command, rank, index: i });
  }

  scored.sort((a, b) => {
    if (a.rank !== b.rank) return a.rank - b.rank;
    const builtinDiff = Number(Boolean(b.command.builtin)) - Number(Boolean(a.command.builtin));
    if (builtinDiff !== 0) return builtinDiff;
    if (queryLower) {
      const lenDiff =
        slashCommandInvokeName(a.command).length - slashCommandInvokeName(b.command).length;
      if (lenDiff !== 0) return lenDiff;
    }
    return a.index - b.index;
  });

  const limited = scored.slice(0, limit);
  const commandItems = limited
    .filter((entry) => (entry.command.kind ?? "command") !== "skill")
    .map((entry) => entry.command);
  const skillItems = limited
    .filter((entry) => entry.command.kind === "skill")
    .map((entry) => entry.command);

  const bestKind: SlashCommandKind = limited[0]?.command.kind === "skill" ? "skill" : "command";
  const groups: SlashCommandGroup[] = [];
  if (bestKind === "skill") {
    if (skillItems.length > 0) groups.push({ kind: "skill", items: skillItems });
    if (commandItems.length > 0) groups.push({ kind: "command", items: commandItems });
  } else {
    if (commandItems.length > 0) groups.push({ kind: "command", items: commandItems });
    if (skillItems.length > 0) groups.push({ kind: "skill", items: skillItems });
  }

  const flat = groups.flatMap((group) => group.items);
  return { groups, flat };
}

/** Match a submitted prompt against a known slash command at the start of the text. */
export function matchSubmittedSlashCommand(
  text: string,
  commands: SlashCommandItem[],
): { command: SlashCommandItem; args: string } | null {
  const trimmed = text.trim();
  if (!trimmed.startsWith("/") && !trimmed.startsWith("$")) return null;
  const match = /^([/$])([^\s/]+)(?:\s+([\s\S]*))?$/.exec(trimmed);
  if (!match) return null;
  const prefix = match[1];
  const token = match[2].toLowerCase();
  const args = (match[3] ?? "").trim();

  for (const command of commands) {
    const cmdPrefix = slashCommandInvokePrefix(command);
    if (prefix === "$" && cmdPrefix !== "$") continue;
    if (prefix === "/" && cmdPrefix !== "/") continue;
    const invokeLower = slashCommandInvokeName(command).toLowerCase();
    const nameLower = command.name.toLowerCase();
    if (token === invokeLower || token === nameLower) {
      return { command, args };
    }
  }
  return null;
}

/** Deduplicate commands by invocation text (earlier items take precedence). */
export function mergeSlashCommands(
  primary: SlashCommandItem[],
  fallback: SlashCommandItem[],
): SlashCommandItem[] {
  const seen = new Set<string>();
  const out: SlashCommandItem[] = [];
  for (const item of [...primary, ...fallback]) {
    const key = formatSlashInvocation(item).toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(item);
  }
  return out;
}

// ── CodeMirror inline slash-command highlight & argument ghost hint ───

const slashCommandsFacet = Facet.define<SlashCommandItem[], SlashCommandItem[]>({
  combine(values) {
    return values[values.length - 1] ?? [];
  },
});

class SlashArgHintWidget extends WidgetType {
  constructor(readonly hint: string) {
    super();
  }

  eq(other: SlashArgHintWidget): boolean {
    return this.hint === other.hint;
  }

  toDOM(): HTMLElement {
    const span = document.createElement("span");
    span.className = "cm-composer-slash-hint";
    span.setAttribute("aria-hidden", "true");
    span.textContent = this.hint;
    return span;
  }
}

function buildSlashDecorations(state: EditorState): DecorationSet {
  const commands = state.facet(slashCommandsFacet);
  if (commands.length === 0) return Decoration.none;

  const byInvocation = new Map<string, SlashCommandItem>();
  for (const command of commands) {
    byInvocation.set(formatSlashInvocation(command).toLowerCase(), command);
  }

  const docText = state.doc.toString();
  const decos: Range<Decoration>[] = [];
  const tokenRe = /(^|\s)([/$][^\s/]+)(?=\s|$)/g;

  for (const match of docText.matchAll(tokenRe)) {
    const leadingLen = match[1].length;
    const token = match[2];
    const from = (match.index ?? 0) + leadingLen;
    const to = from + token.length;
    if (isInsideCode(docText, from)) continue;

    const matched = byInvocation.get(token.toLowerCase());
    if (!matched) continue;
    const atStart = docText.slice(0, from).trim().length === 0;
    if (!atStart && matched.onRun) continue;

    decos.push(
      Decoration.mark({
        class: "cm-composer-slash-cmd",
        attributes: { "data-slash-command": matched.name },
      }).range(from, to),
    );

    // When the user just completed `/command ` at prompt start and the command
    // advertises an argument hint, display a subtle ghost hint after the space.
    if (
      atStart &&
      matched.inputHint &&
      to < docText.length &&
      docText[to] === " " &&
      docText.slice(to + 1).length === 0
    ) {
      const sel = state.selection.main;
      if (sel.empty && sel.from === docText.length) {
        decos.push(
          Decoration.widget({
            widget: new SlashArgHintWidget(matched.inputHint),
            side: 1,
          }).range(docText.length),
        );
      }
    }
  }

  return Decoration.set(decos, true);
}

const slashDecorationsField = StateField.define<DecorationSet>({
  create(state) {
    return buildSlashDecorations(state);
  },
  update(value, tr) {
    if (tr.docChanged || tr.selection || tr.reconfigured) {
      return buildSlashDecorations(tr.state);
    }
    return value;
  },
  provide: (field) => EditorView.decorations.from(field),
});

export function slashCommandPreviewExtension(commands: SlashCommandItem[]): Extension {
  return [slashCommandsFacet.of(commands), slashDecorationsField];
}
