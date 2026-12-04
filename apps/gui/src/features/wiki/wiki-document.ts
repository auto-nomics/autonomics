import { useEffect, useMemo, useSyncExternalStore } from "react";
import type { WikiEntry } from "./wiki-types";
import { setDocumentDirty } from "@/app/workbench/dirty-documents";

type Draft = { title: string; alias: string; tags: string; content: string };
const draftKeys = Object.keys({ title: "", alias: "", tags: "", content: "" }) as (keyof Draft)[];
const fields = (entry: WikiEntry): Draft => ({ title: entry.title, alias: entry.alias.join(", "), tags: entry.tags.join(", "), content: entry.content });
class WikiDocument {
  state: Draft & {
    entry: WikiEntry;
    saving: boolean;
    pendingImages: number;
    /** A newer server copy that could not be applied because the draft
     *  is dirty. The editor offers to load it; saving returns 409 until
     *  the writer resolves the conflict. */
    remote: WikiEntry | null;
  };
  uploads = new Set<string>();
  listeners = new Set<() => void>();
  constructor(entry: WikiEntry) { this.state = { ...fields(entry), entry, saving: false, pendingImages: 0, remote: null }; }
  get dirty() {
    const baseline = fields(this.state.entry);
    return draftKeys.some(key => baseline[key] !== this.state[key]);
  }
  private emit() {
    setDocumentDirty(`wiki:${this.state.entry.id}`, this.dirty || this.state.saving || this.state.pendingImages > 0);
    for (const listener of this.listeners) listener();
  }
  update = (patch: Partial<Draft> & { saving?: boolean }) => { this.state = { ...this.state, ...patch }; this.emit(); };
  accept = (entry: WikiEntry, sent: Draft) => {
    const next = fields(entry);
    for (const key of Object.keys(next) as (keyof Draft)[]) if (this.state[key] !== sent[key]) next[key] = this.state[key];
    this.state = { ...this.state, ...next, entry, remote: null };
    this.emit();
  };
  /** A fresher copy of this entry arrived from the server (live wiki
   *  event). Never touches a dirty draft: a clean document just moves to
   *  the new copy, a dirty one parks it as `remote`. */
  sync = (entry: WikiEntry) => {
    const base = fields(this.state.entry);
    const next = fields(entry);
    const changed = draftKeys.some(key => base[key] !== next[key]);
    if (!changed) {
      if (entry.mtime === this.state.entry.mtime) return;
      // Same text, newer mtime: adopt it so the next save sends it.
      this.state = { ...this.state, entry };
      this.emit();
      return;
    }
    if (!this.dirty) { this.accept(entry, next); return; }
    if (this.state.remote !== entry) {
      this.state = { ...this.state, remote: entry };
      this.emit();
    }
  };
  /** Drop the draft and move to the parked server copy. */
  loadRemote = () => {
    if (!this.state.remote) return;
    this.discard();
  };
  /** Drop the draft and return to the baseline (the parked remote, if any). */
  discard = () => {
    const target = this.state.remote ?? this.state.entry;
    this.state = { ...this.state, ...fields(target), entry: target, remote: null };
    this.emit();
  };
  setUploading = (source: string, pending: boolean) => {
    if (pending) this.uploads.add(source); else this.uploads.delete(source);
    this.state = { ...this.state, pendingImages: this.uploads.size };
    this.emit();
  };
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
      queueMicrotask(() => {
        if (!this.listeners.size && !this.dirty && !this.state.saving && !this.state.pendingImages && documents.get(this.state.entry.id) === this) documents.delete(this.state.entry.id);
      });
    };
  };
  snapshot = () => this.state;
}
const documents = new Map<string, WikiDocument>();
export function insertWikiMarkdown(entry: WikiEntry, markdown: string) {
  let model = documents.get(entry.id);
  if (!model) { model = new WikiDocument(entry); documents.set(entry.id, model); }
  model.update({ content: model.state.content.replace(/\n*$/, "\n\n") + markdown + "\n\n" });
}
export function findWikiDocument(id: string) { return documents.get(id); }
export function useWikiDocument(entry: WikiEntry) {
  const model = useMemo(() => {
    let document = documents.get(entry.id);
    if (!document) { document = new WikiDocument(entry); documents.set(entry.id, document); }
    return document;
  }, [entry.id]);
  useEffect(() => {
    if (model.state.entry !== entry && !model.state.saving) {
      model.sync(entry);
    }
  }, [entry, model]);
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  return { ...state, model };
}
