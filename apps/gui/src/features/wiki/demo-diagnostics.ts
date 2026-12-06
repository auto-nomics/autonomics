export interface DemoDiagnostic {
  entryId: string;
  attachmentId: string;
  title: string;
  status: "loading" | "ready" | "error";
  error: string | null;
  consoleErrors: string[];
  height: number | null;
  updatedAt: number;
}

const diagnostics = new Map<string, DemoDiagnostic>();

function keyOf(entryId: string, attachmentId: string): string {
  return `${entryId}\0${attachmentId}`;
}

export function recordDemoDiagnostic(entry: DemoDiagnostic): void {
  diagnostics.set(keyOf(entry.entryId, entry.attachmentId), entry);
}

export function clearDemoDiagnostic(entryId: string, attachmentId: string): void {
  diagnostics.delete(keyOf(entryId, attachmentId));
}

export function getEntryDemoDiagnostics(entryId: string): DemoDiagnostic[] {
  const result: DemoDiagnostic[] = [];
  for (const item of diagnostics.values()) {
    if (item.entryId === entryId) result.push(item);
  }
  return result.sort((a, b) => a.updatedAt - b.updatedAt);
}
