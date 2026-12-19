export function parseSelectionReplacement(text: string): string | null {
  const value = text.trim();
  if (value.length > 128_000) return null;
  const json = /^```(?:json)?[ \t]*\r?\n([\s\S]*?)\r?\n```$/i.exec(value)?.[1] ?? value;
  try {
    const parsed = JSON.parse(json);
    if (!parsed || typeof parsed !== "object" || Object.keys(parsed).length !== 1 ||
      typeof parsed.replacement !== "string" || parsed.replacement.length > 24_000 ||
      parsed.replacement.includes("\0") || /[\uD800-\uDFFF]/u.test(parsed.replacement)) return null;
    return parsed.replacement;
  } catch {
    return null;
  }
}
