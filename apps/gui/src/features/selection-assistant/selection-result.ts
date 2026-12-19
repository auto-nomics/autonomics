import type { SessionDetail } from "@/features/acp";

export function selectionResult(events: Readonly<SessionDetail["events"]>, turnId: string, readTools = false) {
  const turn = events.filter(event => event.turn_id === turnId).sort((a, b) => a.seq - b.seq);
  const prompt = turn.find(event => event.kind === "user_prompt");
  const end = turn.filter(event => event.kind === "turn_end").at(-1);
  const error = turn.filter(event => event.kind === "error").at(-1);
  return {
    accepted: Boolean(prompt),
    text: turn.filter(event => event.kind === "assistant_message")
      .map(event => typeof event.payload?.text === "string" ? event.payload.text : "").join("\n\n"),
    reason: end ? String(end.payload?.stop_reason ?? "") : undefined,
    error: error ? String(error.payload?.message ?? "") : undefined,
    usedTools: turn.some(event => (event.kind === "tool_call" && (!readTools || ["edit", "delete", "move", "execute"].includes(event.payload?.kind))) ||
      ["permission_request", "permission_resolved"].includes(event.kind)),
  };
}

type Change = { kind: "same" | "remove" | "add"; text: string };

export function selectionDiff(before: string, after: string): Change[] {
  const oldLines = before.split("\n");
  const newLines = after.split("\n");
  let prefix = 0;
  while (prefix < Math.min(oldLines.length, newLines.length) && oldLines[prefix] === newLines[prefix]) prefix++;
  let oldEnd = oldLines.length;
  let newEnd = newLines.length;
  while (oldEnd > prefix && newEnd > prefix && oldLines[oldEnd - 1] === newLines[newEnd - 1]) {
    oldEnd--;
    newEnd--;
  }
  const oldChunk = oldLines.slice(prefix, oldEnd);
  const newChunk = newLines.slice(prefix, newEnd);
  const rows: Change[] = oldLines.slice(0, prefix).map(text => ({ kind: "same", text }));
  const width = newChunk.length + 1;
  if ((oldChunk.length + 1) * width > 65_536) {
    for (const text of oldChunk) rows.push({ kind: "remove", text });
    for (const text of newChunk) rows.push({ kind: "add", text });
  } else {
    const lengths = new Uint16Array((oldChunk.length + 1) * width);
    for (let i = oldChunk.length - 1; i >= 0; i--) {
      for (let j = newChunk.length - 1; j >= 0; j--) {
        const at = i * width + j;
        lengths[at] = oldChunk[i] === newChunk[j] ? lengths[at + width + 1] + 1 :
          Math.max(lengths[at + width], lengths[at + 1]);
      }
    }
    let i = 0;
    let j = 0;
    while (i < oldChunk.length || j < newChunk.length) {
      if (i < oldChunk.length && j < newChunk.length && oldChunk[i] === newChunk[j]) {
        rows.push({ kind: "same", text: oldChunk[i++] });
        j++;
      } else if (i < oldChunk.length && (j === newChunk.length || lengths[(i + 1) * width + j] >= lengths[i * width + j + 1])) {
        rows.push({ kind: "remove", text: oldChunk[i++] });
      } else {
        rows.push({ kind: "add", text: newChunk[j++] });
      }
    }
  }
  for (const text of oldLines.slice(oldEnd)) rows.push({ kind: "same", text });
  return rows;
}

export function changedSpan(text: string, other: string): [string, string, string] {
  const a = Array.from(text);
  const b = Array.from(other);
  let start = 0;
  while (start < Math.min(a.length, b.length) && a[start] === b[start]) start++;
  let end = a.length;
  let bEnd = b.length;
  while (end > start && bEnd > start && a[end - 1] === b[bEnd - 1]) {
    end--;
    bEnd--;
  }
  return [a.slice(0, start).join(""), a.slice(start, end).join(""), a.slice(end).join("")];
}

