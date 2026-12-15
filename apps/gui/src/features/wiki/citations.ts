const KEY = String.raw`[A-Za-z0-9_][A-Za-z0-9_.\-]*`;
export const CITATION_GROUP = String.raw`\[@(${KEY}(?:[ \t]*;[ \t]*@${KEY})*)\]`;
export const CITATION_AT_START = new RegExp(`^${CITATION_GROUP}`);
export const CITATION_MARK = ".md-citation[data-citekey], .md-citation[data-citekeys]";

export function createCitationNumbering() {
  const numbers = new Map<string, number>();
  return (key: string) => {
    if (!numbers.has(key)) numbers.set(key, numbers.size + 1);
    return numbers.get(key)!;
  };
}

// Comark needs separate tokens for tags and their contents. The native
// CodeMirror live-preview editor joins them into HTML on the enclosing superscript.
export function citationParts(group: string, numberOf: ReturnType<typeof createCitationNumbering>) {
  const refs = group.split(/[ \t]*;[ \t]*@/).map(key => ({ key, number: numberOf(key) }));
  const parts: { type: "html_inline" | "text"; content: string }[] = [];
  for (let i = 0; i < refs.length;) {
    let end = i + 1;
    while (end < refs.length && refs[end].number === refs[end - 1].number + 1) end++;
    if (end - i < 3) end = i + 1;

    const { key, number } = refs[i];
    const range = end - i > 1;
    // Keys come from CITATION_GROUP, which only accepts ASCII letters, digits,
    // periods, underscores and hyphens.
    const data = range ? `data-citekeys="${refs.slice(i, end).map(ref => ref.key).join(" ")}"` : `data-citekey="${key}"`;
    if (i) parts.push({ type: "text", content: "," });
    parts.push(
      { type: "html_inline", content: `<a class="md-citation" ${data} data-cite-number="${number}" tabindex="0" role="${range ? "button" : "link"}"${range ? ' aria-haspopup="dialog"' : ""}>` },
      { type: "text", content: range ? `${number}–${refs[end - 1].number}` : String(number) },
      { type: "html_inline", content: "</a>" },
    );
    i = end;
  }
  return parts;
}
