import { createContext, useContext, useLayoutEffect, useRef, type RefObject } from "react";

export type DemoJson = null | boolean | number | string | DemoJson[] | { [key: string]: DemoJson };

export type DemoSnapshot = {
  state: Record<string, DemoJson>;
  observations?: Record<string, DemoJson>;
  description?: string;
};

export type DemoAction = {
  description: string;
  /** Validate input before updating state. Throw to reject it. */
  run: (input: DemoJson) => void;
};

type Interaction = {
  snapshot: DemoSnapshot;
  actions: Record<string, DemoAction>;
};

export const DemoInteractionContext = createContext<((interaction: RefObject<Interaction>) => () => void) | null>(null);

/** Expose a committed snapshot and synchronous actions to a compatible demo host. */
export function useDemoInteraction(snapshot: DemoSnapshot, actions: Record<string, DemoAction>) {
  const register = useContext(DemoInteractionContext);
  const interaction = useRef({ snapshot, actions });
  useLayoutEffect(() => {
    interaction.current = { snapshot, actions };
  });
  useLayoutEffect(() => register?.(interaction), [register]);
}
