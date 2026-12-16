import { useMediaQuery } from "./use-media-query";

/**
 * Phone-sized viewport. Matches Tailwind's `max-md:` variant (< 768px), the
 * breakpoint where the workbench swaps its desktop chrome (activity rail,
 * tab strip, status bar, resizable bottom panel) for the mobile shell
 * (top app bar, bottom navigation, tab switcher, bottom sheets).
 */
export const MOBILE_QUERY = "(max-width: 767px)";

export function useIsMobile(): boolean {
  return useMediaQuery(MOBILE_QUERY);
}

/** Primary input is a finger (phones, tablets). Mirrors Tailwind's `pointer-coarse:` variant. */
export function useCoarsePointer(): boolean {
  return useMediaQuery("(pointer: coarse)");
}
