/**
 * The one creation path for wiki entries from the GUI: the sidebar's new-entry
 * button, the palette command and the palette's "create from query" row all
 * call this. Creates the entry, refreshes listings, then opens it as an editor
 * tab through the opener bridge.
 */

import i18n from "@/i18n";
import { toast } from "sonner";
import { createEntry } from "./wiki-api";
import { bumpWikiRevision, openWikiEntry } from "./wiki-state";

/** Callers have no in-flight state of their own (palette commands), so a
 *  second invocation while the first request is pending is dropped rather
 *  than creating a duplicate entry. */
let inFlight = false;

/** Returns the new entry id, or null when nothing was created. */
export async function createWikiEntry(title?: string): Promise<string | null> {
  if (inFlight) return null;
  const name = title?.trim() || i18n.t("wiki:surface.untitled", { time: new Date().toLocaleString() });
  inFlight = true;
  try {
    const created = await createEntry({ title: name, content: `# ${name}\n\n`, tags: [] });
    bumpWikiRevision();
    openWikiEntry(created.id, { title: name });
    toast.success(i18n.t("wiki:surface.createdToast", { title: name }));
    return created.id;
  } catch (error) {
    toast.error((error as Error).message);
    return null;
  } finally {
    inFlight = false;
  }
}
