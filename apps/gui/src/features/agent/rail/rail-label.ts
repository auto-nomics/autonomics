// Port of Orca's native-chat-rail-item-label.ts.
import type { TFunction } from "i18next";
import type { RailItem } from "./rail-items";

export function railItemLabel(item: RailItem, t: TFunction): string {
  if (item.text.length > 0) return item.text;
  return item.hasImages ? t("transcript.railImageMessage") : t("transcript.railEmptyMessage");
}
