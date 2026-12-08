/**
 * App-level alert notice: the shadcn alert-dialog anatomy rendered through
 * the shared Dialog primitives, mounted once on document.body and driven
 * imperatively. Replaces `window.alert` in async catch handlers and
 * precondition checks — a single acknowledge action, no cancel, and the
 * promise resolves once the dialog is dismissed.
 */

import { createRoot, type Root } from "react-dom/client";
import { Dialog as Primitive } from "@base-ui/react/dialog";
import i18n from "@/i18n";
import { Button } from "@/components/ui/button";
import { Dialog, DialogPortal, DialogOverlay, DialogHeader, DialogTitle, DialogDescription, DialogFooter } from "@/components/ui/dialog";
import type { AlertDialogOptions } from "@/components/ui/alert-dialog";

export type AppAlertOptions = Pick<AlertDialogOptions, "title" | "description" | "actionLabel" | "destructive">;

let root: Root | null = null;
let pending: (() => void) | null = null;

function ensureRoot(): Root {
  if (!root) {
    // display:contents keeps the portal host out of layout.
    const host = document.createElement("div");
    host.style.display = "contents";
    document.body.append(host);
    root = createRoot(host);
  }
  return root;
}

/** Acknowledge the open dialog and resolve its promise. */
function dismiss() {
  const done = pending;
  pending = null;
  root?.render(null);
  done?.();
}

export function appAlert(options: AppAlertOptions): Promise<void> {
  // A second alert supersedes the first, matching native alert queueing.
  if (pending) dismiss();
  return new Promise((resolve) => {
    pending = resolve;
    ensureRoot().render(
      <Dialog open onOpenChange={(open) => { if (!open) dismiss(); }}>
        <DialogPortal>
          <DialogOverlay className="z-[230]" />
          <Primitive.Popup role="alertdialog" className="fixed top-1/2 left-1/2 z-[230] grid w-full max-w-[calc(100%-2rem)] -translate-x-1/2 -translate-y-1/2 gap-4 rounded-xl bg-popover p-4 text-sm text-popover-foreground ring-1 ring-foreground/10 outline-none sm:max-w-sm">
            <DialogHeader>
              <DialogTitle>{options.title}</DialogTitle>
              {options.description && <DialogDescription>{options.description}</DialogDescription>}
            </DialogHeader>
            <DialogFooter>
              <Button variant={options.destructive ? "destructive" : "default"} onClick={dismiss}>
                {options.actionLabel ?? i18n.t("common:alert.ok")}
              </Button>
            </DialogFooter>
          </Primitive.Popup>
        </DialogPortal>
      </Dialog>,
    );
  });
}
