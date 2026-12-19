import { useEffect, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { Button } from "@/components/ui/button";
import { GatewayHttpError } from "@/gateway";
import { Textarea } from "@/components/ui/textarea";
import { Input } from "@/components/ui/input";
import { cellSummary, MarkdownBlock } from "./cell-renderers";
import {
  editWikiCellBody,
  findEntryByTitle,
  getWikiCell,
  referenceWikiCell,
  renameWikiCell,
  type StandaloneWikiCell,
} from "./wiki-api";
import { bumpWikiRevision, openWikiEntry, useWikiRevision } from "./wiki-state";

export function WikiCellTab({ id, onTitle }: { id: string; onTitle: (title: string) => void }) {
  const { t } = useTranslation("wiki");
  const revision = useWikiRevision();
  const [cell, setCell] = useState<StandaloneWikiCell>();
  const [title, setTitle] = useState<string>();
  const [entryTitle, setEntryTitle] = useState("");
  const [failure, setFailure] = useState("");
  const [pending, setPending] = useState(false);
  const [draft, setDraft] = useState<{ kind: string; body: unknown; text: string }>();
  const [bodyError, setBodyError] = useState("");

  useEffect(() => {
    let current = true;
    void getWikiCell(id).then((next) => {
      if (!current) return;
      setCell(next);
      setFailure("");
    }).catch((error: Error) => {
      if (current) setFailure(error.message);
    });
    return () => { current = false; };
  }, [id, revision]);

  const displayTitle = cell ? cellSummary(cell) : "";
  useEffect(() => {
    if (displayTitle) onTitle(displayTitle);
  }, [displayTitle, onTitle]);

  if (failure && !cell) return <p role="alert" className="p-4 text-destructive">{failure}</p>;
  if (!cell) return <p className="p-4 text-muted-foreground">{t("cellLibrary.loading")}</p>;

  async function saveBody(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!draft || pending) return;
    let body: unknown = draft.text;
    if (draft.kind !== "md" && draft.kind !== "note") {
      try {
        body = JSON.parse(draft.text);
      } catch {
        setBodyError(t("cellLibrary.invalidJson"));
        return;
      }
    }
    setPending(true);
    setBodyError("");
    try {
      setCell(await editWikiCellBody(id, draft.kind, draft.body, body));
      setDraft(undefined);
      bumpWikiRevision();
    } catch (error) {
      if (error instanceof GatewayHttpError && error.status === 409) bumpWikiRevision();
      setBodyError((error as Error).message);
    } finally {
      setPending(false);
    }
  }

  return (
    <div className="h-full overflow-auto">
      <div className="mx-auto flex max-w-4xl flex-col gap-6 p-5 sm:p-8">
        <form className="flex items-end gap-2" onSubmit={async (event) => {
          event.preventDefault();
          if (pending || title === undefined) return;
          setPending(true);
          try {
            setCell(await renameWikiCell(id, title));
            setTitle(undefined);
            bumpWikiRevision();
          } catch (error) {
            toast.error((error as Error).message);
          } finally {
            setPending(false);
          }
        }}>
          <label className="min-w-0 flex-1 space-y-1 text-sm">
            <span>{t("cellLibrary.title")}</span>
            <Input value={title ?? cell.title ?? ""} placeholder={displayTitle} onChange={(event) => setTitle(event.target.value)} />
          </label>
          <Button type="submit" disabled={pending || title === undefined}>{t("cellLibrary.saveTitle")}</Button>
        </form>
        <form className="flex items-end gap-2 border-b pb-5" onSubmit={async (event) => {
          event.preventDefault();
          if (pending || !entryTitle.trim()) return;
          setPending(true);
          try {
            const entry = await findEntryByTitle(entryTitle.trim());
            if (!entry) {
              toast.error(t("cellLibrary.entryMissing"));
              return;
            }
            await referenceWikiCell(entry.id, id);
            setEntryTitle("");
            bumpWikiRevision();
            toast.success(t("cellLibrary.referenced", { title: entry.title }), {
              action: { label: t("cellLibrary.openEntry"), onClick: () => openWikiEntry(entry.id, { title: entry.title }) },
            });
          } catch (error) {
            toast.error((error as Error).message);
          } finally {
            setPending(false);
          }
        }}>
          <label className="min-w-0 flex-1 space-y-1 text-sm">
            <span>{t("cellLibrary.entryTitle")}</span>
            <Input value={entryTitle} onChange={(event) => setEntryTitle(event.target.value)} />
          </label>
          <Button type="submit" variant="outline" disabled={pending || !entryTitle.trim()}>{t("cellLibrary.reference")}</Button>
        </form>
        {failure && <p role="alert" className="text-sm text-destructive">{failure}</p>}
        <section className="space-y-3">
          <div className="flex items-center justify-between gap-2">
            <h2 className="text-sm font-medium">{t("cellLibrary.body")}</h2>
            {!draft && (
              <Button type="button" size="sm" variant="outline" onClick={() => {
                setBodyError("");
                setDraft({
                  kind: cell.kind,
                  body: cell.body,
                  text: cell.kind === "md" || cell.kind === "note"
                    ? String(cell.body ?? "")
                    : JSON.stringify(cell.body ?? null, null, 2),
                });
              }}>{t("cellLibrary.editBody")}</Button>
            )}
          </div>
          {draft ? (
            <form className="space-y-2" onSubmit={saveBody}>
              <Textarea
                aria-label={t("cellLibrary.body")}
                className="min-h-48 font-mono"
                autoFocus
                disabled={pending}
                spellCheck={false}
                value={draft.text}
                onChange={(event) => setDraft({ ...draft, text: event.target.value })}
              />
              {bodyError && <p role="alert" className="text-sm text-destructive">{bodyError}</p>}
              <div className="flex gap-2">
                <Button type="submit" disabled={pending}>{t("cellLibrary.saveBody")}</Button>
                <Button type="button" variant="outline" disabled={pending} onClick={() => setDraft(undefined)}>
                  {t("cellLibrary.cancelEdit")}
                </Button>
              </div>
            </form>
          ) : cell.markdown ? (
            <MarkdownBlock
              content={cell.markdown}
              cacheKey={`cell:${id}`}
              onOpenEntry={(entryId, newTab) => openWikiEntry(entryId, { forceNew: newTab })}
              onMissingLink={(target) => toast.error(t("cellLibrary.missingLink", { target }))}
            />
          ) : <p className="text-sm text-muted-foreground">{t("cellLibrary.emptyBody")}</p>}
        </section>
        <section className="space-y-2 border-t pt-4">
          <h2 className="text-sm font-medium">{t("cellLibrary.referencingEntries")}</h2>
          {cell.references?.length ? (
            <ul className="space-y-1 text-sm">
              {cell.references.map((reference) => (
                <li key={reference.entry_id} className="flex items-center gap-2">
                  {reference.recycled ? <span>{reference.title}</span> : (
                    <button type="button" className="text-primary hover:underline" onClick={() => {
                      openWikiEntry(reference.entry_id, { title: reference.title });
                    }}>{reference.title}</button>
                  )}
                  {reference.stored && <span className="text-xs text-muted-foreground">{t("cellLibrary.storedReference")}</span>}
                  {reference.recycled && <span className="text-xs text-muted-foreground">{t("cellLibrary.recycledReference")}</span>}
                </li>
              ))}
            </ul>
          ) : <p className="text-sm text-muted-foreground">{t("cellLibrary.noReferences")}</p>}
        </section>
      </div>
    </div>
  );
}
