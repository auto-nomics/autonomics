import { useState } from "react";
import { useTranslation } from "react-i18next";
import { gatewayRequest } from "@/gateway";
import type { BibCollection, BibDetail } from "@/types";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { SearchDialog } from "./search-dialog";
import { collectionPath } from "./collection-tree-model";

export function BatchOrganize({ ids, collections, onClose, onChanged }: {
  ids: string[]; collections: BibCollection[]; onClose: () => void; onChanged: () => void;
}) {
  const { t } = useTranslation("bibliography");
  const [operation, setOperation] = useState("add-tags");
  const [tags, setTags] = useState("");
  const [collection, setCollection] = useState("");
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<string[]>([]);
  const [failures, setFailures] = useState<Array<{ id: string; error: string }>>([]);
  const [started, setStarted] = useState(false);
  const run = async () => {
    setBusy(true); setFailures([]); setStarted(true);
    const completed = new Set(done);
    const failed: Array<{ id: string; error: string }> = [];
    const values = [...new Set(tags.split(",").map(value => value.trim()).filter(Boolean))];
    for (const id of ids.filter(id => !completed.has(id))) {
      try {
        if (operation.endsWith("tags")) {
          const detail: BibDetail = await gatewayRequest("GET", `/bib/articles/${encodeURIComponent(id)}`);
          const current = detail.article.keywords ?? [];
          const keywords = operation === "add-tags" ? [...new Set([...current, ...values])] : current.filter(tag => !values.includes(tag));
          await gatewayRequest("PUT", `/bib/articles/${encodeURIComponent(id)}`, { ...detail.article, keywords, expected_revision: detail.revision });
        } else {
          await gatewayRequest(operation === "add-collection" ? "POST" : "DELETE",
            `/bib/collections/${encodeURIComponent(collection)}/articles${operation === "remove-collection" ? `/${encodeURIComponent(id)}` : ""}`,
            operation === "add-collection" ? { article_id: id } : undefined);
        }
        completed.add(id); setDone([...completed]);
      } catch (failure) { failed.push({ id, error: String(failure) }); }
    }
    setFailures(failed); setBusy(false); onChanged();
  };
  return <SearchDialog title={t("batchOrganize.title")} onClose={() => { if (!busy) onClose(); }} footer={
    <div className="flex justify-end gap-2"><Button variant="ghost" disabled={busy} onClick={onClose}>{t("batchOrganize.close")}</Button>
      <Button disabled={busy || done.length === ids.length || (operation.endsWith("tags") ? !tags.split(",").some(value => value.trim()) : !collection)} onClick={() => void run()}>{busy ? t("batchOrganize.applying") : failures.length ? t("batchOrganize.retryFailed") : t("batchOrganize.apply")}</Button></div>
  }>
    <p className="mb-3 text-sm">{t("batchOrganize.summary", { selected: ids.length, updated: done.length })}</p>
    <fieldset disabled={busy || started} className="space-y-3">
      <label className="block">{t("batchOrganize.operation")}<Select items={{ "add-tags": t("batchOrganize.opAddTags"), "remove-tags": t("batchOrganize.opRemoveTags"), "add-collection": t("batchOrganize.opAddCollection"), "remove-collection": t("batchOrganize.opRemoveCollection") }} value={operation} onValueChange={next => next && setOperation(next)}>
        <SelectTrigger aria-label={t("batchOrganize.operationAria")} className="mt-1 w-full"><SelectValue /></SelectTrigger>
        <SelectContent><SelectItem value="add-tags">{t("batchOrganize.opAddTags")}</SelectItem><SelectItem value="remove-tags">{t("batchOrganize.opRemoveTags")}</SelectItem><SelectItem value="add-collection">{t("batchOrganize.opAddCollection")}</SelectItem><SelectItem value="remove-collection">{t("batchOrganize.opRemoveCollection")}</SelectItem></SelectContent>
      </Select></label>
      {operation.endsWith("tags") ? <label className="block">{t("batchOrganize.tags")}<Input aria-label={t("batchOrganize.tagsAria")} value={tags} onChange={event => setTags(event.target.value)} /></label>
        : <label className="block">{t("batchOrganize.collection")}<Select items={[{ value: "", label: t("batchOrganize.selectCollection") }, ...collections.filter(item => !item.deleted).map(item => ({ value: item.id, label: collectionPath(collections, item.id) }))]} value={collection} onValueChange={next => next !== null && setCollection(next)}><SelectTrigger aria-label={t("batchOrganize.collectionAria")} className="mt-1 w-full"><SelectValue placeholder={t("batchOrganize.selectCollection")} /></SelectTrigger><SelectContent className="max-w-(--available-width)"><SelectItem value="">{t("batchOrganize.selectCollection")}</SelectItem>{collections.filter(item => !item.deleted).map(item => <SelectItem key={item.id} value={item.id} className="whitespace-normal break-words">{collectionPath(collections, item.id)}</SelectItem>)}</SelectContent></Select></label>}
    </fieldset>
    {failures.length > 0 && <div role="alert" className="mt-3 text-sm text-destructive"><p>{t("batchOrganize.failures", { count: failures.length })}</p><ul>{failures.map(item => <li key={item.id}>{item.id}: {item.error}</li>)}</ul></div>}
    {done.length === ids.length && <p role="status" className="mt-3 text-sm">{t("batchOrganize.allUpdated")}</p>}
  </SearchDialog>;
}
