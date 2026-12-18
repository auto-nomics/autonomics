export type AcpWorkspaceFileSpec = {
  workspaceId: string;
  path: string;
  writable: boolean;
  position?: { lineNumber: number; column: number };
};

let opener: ((file: AcpWorkspaceFileSpec) => void) | undefined;

export function registerAcpWorkspaceFileOpener(open: typeof opener): void {
  opener = open;
}

export function openAcpWorkspaceFile(file: AcpWorkspaceFileSpec): void {
  opener?.(file);
}
