export const WIKI_DEMO_MIME = "application/vnd.autonomics.demo+tsx";
const uuid = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
const reference = new RegExp(`^wiki-demo://(${uuid})/(${uuid})$`, "i");

export type DemoReference = { entryId: string; attachmentId: string };

export function parseDemoBlock(source: string): (DemoReference & { title?: string }) | undefined {
  const [uri, title] = source.trim().split(/\r?\n/, 2);
  const match = reference.exec(uri.trim());
  if (!match) return;
  return {
    entryId: match[1].toLowerCase(),
    attachmentId: match[2].toLowerCase(),
    title: title?.trim().replace(/^title\s+/i, "").slice(0, 200) || undefined,
  };
}

export function wikiDemoMarkdown({ entryId, attachmentId }: DemoReference, filename: string) {
  const title = filename.replace(/\.tsx$/i, "").replace(/[\r\n]/g, " ").trim();
  return ["```wiki-demo", "wiki-demo://" + entryId + "/" + attachmentId, "title " + title, "```"].join("\n");
}
