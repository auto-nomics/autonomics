import { useCallback, useLayoutEffect } from "react";
import { File } from "lucide-react";
import i18next from "i18next";
import { acpFileLocation, AcpWorkspaceFile, registerAcpWorkspaceFileOpener, type AcpWorkspaceFileSpec } from "@/features/acp";
import { registerEditorKind, type EditorContext } from "../editor-registry";
import { setEditorSelection, sourceRange } from "@/features/context";
import { resolveEditorTitle } from "../editor-tab-api";
import { openEditor, patchEditorParams } from "../workbench-store";

const KIND = "acp-workspace-file";
const closeStates = new Map<string, { dirty: boolean; saving: boolean }>();

function WorkspaceFileBody({ editor }: EditorContext) {
  const { workspaceId, path, writable, position } = editor.params as AcpWorkspaceFileSpec;
  const onCloseStateChange = useCallback((dirty: boolean, saving: boolean) => {
    if (dirty || saving) closeStates.set(editor.id, { dirty, saving });
    else closeStates.delete(editor.id);
  }, [editor.id]);
  useLayoutEffect(() => () => { closeStates.delete(editor.id); }, [editor.id]);
  return (
    <AcpWorkspaceFile
      workspaceId={workspaceId}
      path={path}
      writable={writable}
      position={position}
      onCloseStateChange={onCloseStateChange}
      onSelectionChange={(text, lines, ranges) => setEditorSelection({
        editorId: editor.id,
        editorKind: editor.kind,
        editorTitle: resolveEditorTitle(editor),
        text,
        source: `acp:${workspaceId}/${path}${lines ? `#${lines}` : ""}`,
        location: { ...acpFileLocation(workspaceId, path), ranges: ranges?.map(sourceRange) },
        range: null,
      })}
    />
  );
}

export function registerAcpWorkspaceFileEditorKind(): void {
  registerEditorKind({
    kind: KIND,
    title: ({ params }) => String(params.path).split("/").pop() ?? String(params.path),
    name: ({ params }) => String(params.path),
    icon: () => File,
    body: WorkspaceFileBody,
    mount: "keep-alive",
    confirmLeave: ({ id }) => {
      const state = closeStates.get(id);
      return Boolean(state?.saving || (state?.dirty && !window.confirm(i18next.t("acp:workspace.fileDiscardPrompt"))));
    },
  });

  registerAcpWorkspaceFileOpener(({ workspaceId, path, writable, position }) => {
    const id = openEditor({ kind: KIND, params: { workspaceId, path } });
    patchEditorParams(id, { writable, position });
  });
}
