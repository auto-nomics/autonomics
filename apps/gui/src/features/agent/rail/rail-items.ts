// Port of Orca's components/native-chat/viewport/rail/native-chat-message-rail-items.ts.

import { useEffect, useMemo, useRef } from "react";
import { parseContextMessage } from "@/features/context/context-model";
import type { ChatItem } from "@/types";

/** The rail never draws more ticks than this; a longer thread is sampled and listed. */
export const RAIL_MAX_TICKS = 20;

/** Each tick's hit height: 4.5px padding either side of a 2px mark. */
export const RAIL_TICK_PITCH_PX = 11;
const RAIL_MIN_TICKS = 3;
/** The rail is centered in the list, so this share leaves room above and below it before the composer. */
const RAIL_MAX_HEIGHT_SHARE = 0.7;
/** Reply previews stop here; prompts stop at the same bound the list searches. */
export const RAIL_PREVIEW_MAX_CHARS = 600;
export const RAIL_SEARCH_MAX_CHARS = 200;

/** Ticks that fit within 70% of the list pane's height, capped at the long-thread maximum. */
export function railTickCapacity(listHeight: number): number {
  const fit = Math.floor((listHeight * RAIL_MAX_HEIGHT_SHARE) / RAIL_TICK_PITCH_PX);
  return Math.min(RAIL_MAX_TICKS, Math.max(RAIL_MIN_TICKS, fit));
}

export type RailItem = {
  id: number;
  /** The message's place in the whole conversation. */
  index: number;
  /** Preview prose, whitespace collapsed. Empty when the message is images only. */
  text: string;
  hasImages: boolean;
  /** When it was sent; null for reconstructed history, whose timestamps are synthetic. */
  timestamp: number | null;
  /** Preview of the agent's reply. */
  reply: string;
};

/** Message rows carry this attribute so the rail can locate them. */
export const MESSAGE_ATTR = "data-transcript-message";
export const ROW_SELECTOR = `[${MESSAGE_ATTR}]`;

const previews = new WeakMap<ChatItem, { text: string; hasImages: boolean }>();

function userPreview(message: ChatItem): { text: string; hasImages: boolean } {
  let preview = previews.get(message);
  if (!preview) {
    const attached = parseContextMessage(message.text);
    preview = {
      text: (attached?.text ?? message.text).replace(/\s+/g, " ").trim(),
      hasImages: Boolean(attached?.resources.some((resource) => resource.kind === "image")),
    };
    previews.set(message, preview);
  }
  return preview;
}

const replies = new WeakMap<ChatItem, string>();

function replyPreview(message: ChatItem): string {
  let reply = replies.get(message);
  if (reply === undefined) {
    const flat = message.text.replace(/\s+/g, " ").trim();
    reply = flat.length > RAIL_PREVIEW_MAX_CHARS ? `${flat.slice(0, RAIL_PREVIEW_MAX_CHARS)}…` : flat;
    replies.set(message, reply);
  }
  return reply;
}

export type RailItems = {
  items: readonly RailItem[];
  /** The user message each assistant row belongs to, for resolving the row at the top edge. */
  ownerOf: ReadonlyMap<number, number>;
};

/** Every user message, oldest first, each with the first reply that follows it.
 *  Unchanged messages keep their item, so streaming text only replaces the last one. */
export function buildRailItems(messages: readonly ChatItem[], previous: readonly RailItem[] = []): RailItems {
  const items: RailItem[] = [];
  const ownerOf = new Map<number, number>();
  let open: RailItem | null = null;
  let openIndex = -1;
  messages.forEach((message, index) => {
    if (message.role === "user") {
      const preview = userPreview(message);
      const prior = previous[items.length];
      const timestamp = message.fromHistory ? null : message.time;
      open =
        prior?.id === message.id && prior.index === index && prior.text === preview.text &&
        prior.hasImages === preview.hasImages && prior.timestamp === timestamp
          ? prior
          : { id: message.id, index, text: preview.text, hasImages: preview.hasImages, timestamp, reply: "" };
      openIndex = items.length;
      items.push(open);
    } else if (message.role === "assistant") {
      if (open) {
        const reply = replyPreview(message);
        if (reply !== open.reply) {
          open = { ...open, reply };
          items[openIndex] = open;
        }
        ownerOf.set(message.id, open.id);
      }
    }
  });
  const same =
    items.length === previous.length && items.every((item, index) => item === previous[index]);
  return { items: same ? previous : items, ownerOf };
}

export function useRailItems(messages: readonly ChatItem[]): RailItems {
  const previousRef = useRef<readonly RailItem[]>([]);
  const built = useMemo(() => buildRailItems(messages, previousRef.current), [messages]);
  // Written after commit so a discarded render cannot become the next one's baseline.
  useEffect(() => {
    previousRef.current = built.items;
  }, [built]);
  return built;
}

/** Sample evenly while keeping both ends, the active tick and every focused/previewed tick. */
export function selectRailTicks({
  items,
  keepIds = [],
  maxTicks = RAIL_MAX_TICKS,
}: {
  items: readonly RailItem[];
  keepIds?: readonly (number | null)[];
  maxTicks?: number;
}): readonly RailItem[] {
  if (items.length <= maxTicks) return items;

  const maxIndex = items.length - 1;
  const sampled = new Set<number>();
  for (let slot = 0; slot < maxTicks; slot += 1) sampled.add(Math.round((slot * maxIndex) / (maxTicks - 1)));

  const kept = new Set<number>([0, maxIndex]);
  for (const id of keepIds) {
    if (id === null) continue;
    const index = items.findIndex((item) => item.id === id);
    if (index >= 0) kept.add(index);
  }
  for (const keep of kept) {
    if (sampled.has(keep)) continue;
    sampled.add(keep);
    // Evict only unkept interior neighbors so sampling cannot imply a false thread start/end.
    let evict: number | null = null;
    let evictDistance = Number.POSITIVE_INFINITY;
    for (const index of sampled) {
      const distance = Math.abs(index - keep);
      if (!kept.has(index) && distance < evictDistance) {
        evict = index;
        evictDistance = distance;
      }
    }
    if (evict !== null) sampled.delete(evict);
  }

  return [...sampled].sort((left, right) => left - right).map((index) => items[index]);
}
