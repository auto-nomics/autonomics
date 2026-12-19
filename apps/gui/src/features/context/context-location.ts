export type SourceRange = {
  startLineNumber: number;
  startColumn: number;
  endLineNumber: number;
  endColumn: number;
};

// Monaco ranges are one-based. Rendered text offsets count UTF-16 code units
// from the selected content root. Both use an exclusive end.
export type ContextLocation = {
  uri: string;
  [field: string]: unknown;
};

export function sourceRange({ startLineNumber, startColumn, endLineNumber, endColumn }: SourceRange): SourceRange {
  return { startLineNumber, startColumn, endLineNumber, endColumn };
}

export function renderedTextOffset(root: HTMLElement, node: Node, offset: number): number {
  const prefix = document.createRange();
  prefix.selectNodeContents(root);
  prefix.setEnd(node, offset);
  return prefix.toString().length;
}
