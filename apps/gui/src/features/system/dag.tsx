//! DAG graph helpers shared with the live minimap. The full-page DAG view is
//! gone: the flow editor is where a run is inspected, and the minimap in the
//! agent inspector is what remains of the graph.

import type { DagSnapshot } from "@/types";

export function dagStatus(status: unknown) {
  if (typeof status === "string") return status.toLowerCase();
  if (status && typeof status === "object") return Object.keys(status)[0]?.toLowerCase() ?? "pending";
  return "pending";
}


export function calculateLevels(snapshot: DagSnapshot) {
  const incoming = new Map(snapshot.nodes.map((node) => [node.id, 0]));
  const outgoing = new Map(snapshot.nodes.map((node) => [node.id, [] as string[]]));
  for (const edge of snapshot.edges) {
    incoming.set(edge.to, (incoming.get(edge.to) ?? 0) + 1);
    outgoing.get(edge.from)?.push(edge.to);
  }
  const levels = new Map(snapshot.nodes.map((node) => [node.id, 0]));
  const remaining = new Map(incoming);
  const queue = snapshot.nodes.filter((node) => (incoming.get(node.id) ?? 0) === 0).map((node) => node.id);
  for (let cursor = 0; cursor < queue.length; cursor++) {
    const id = queue[cursor];
    for (const next of outgoing.get(id) ?? []) {
      levels.set(next, Math.max(levels.get(next) ?? 0, (levels.get(id) ?? 0) + 1));
      const count = (remaining.get(next) ?? 1) - 1;
      remaining.set(next, count);
      if (count === 0) queue.push(next);
    }
  }
  return levels;
}
