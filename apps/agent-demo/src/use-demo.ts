import { animate } from "animejs";
import { createContext, useCallback, useContext, useEffect, useRef, useState, type RefObject } from "react";

type DemoPlayback = {
  play: () => void;
  pause: () => void;
  reset: () => void;
  goToStep: (index: number) => void;
  steps: readonly { title: string }[];
};

/** Hosts use the same controls as StepControls. Standalone demos need no provider. */
export const DemoPlaybackContext = createContext<((control: RefObject<DemoPlayback>) => () => void) | null>(null);

export type DemoTransition = {
  duration?: number;
  ease?: "linear" | "outQuad" | "inOutSine" | "inOutCubic";
};

export type DemoStep<State> = DemoTransition & {
  title: string;
  description?: string;
  values: Partial<State>;
  hold?: number;
};

/**
 * Own the numeric state for a React demo and interpolate it between presets.
 * Intermediate values are ordinary React state, so any child can use them.
 */
export function useDemo<State extends Record<keyof State, number>>(
  initial: State,
  steps: readonly DemoStep<State>[] = [],
) {
  const defaults = useRef(initial);
  const [values, setState] = useState<State>(() => ({ ...initial, ...steps[0]?.values }));
  const [step, setStep] = useState(steps.length ? 0 : -1);
  const [playing, setPlaying] = useState(false);
  const live = useRef(values);
  const currentStep = useRef(step);
  const tween = useRef<ReturnType<typeof animate> | null>(null);
  const delay = useRef<number | null>(null);

  const cancelMotion = useCallback(() => {
    tween.current?.cancel();
    tween.current = null;
    if (delay.current !== null) window.clearTimeout(delay.current);
    delay.current = null;
  }, []);
  useEffect(() => cancelMotion, [cancelMotion]);

  function commit(next: State) {
    live.current = next;
    setState(next);
  }

  function pause() {
    cancelMotion();
    setPlaying(false);
  }

  function setValues(update: Partial<State> | ((previous: State) => Partial<State>)) {
    pause();
    currentStep.current = -1;
    setStep(-1);
    commit({ ...live.current, ...(typeof update === "function" ? update(live.current) : update) });
  }

  function transition(target: State, options: DemoTransition = {}, finish?: () => void) {
    const start = live.current;
    const keys = Object.keys(target) as (keyof State)[];
    const duration = options.duration ?? 650;
    if (duration <= 0 || window.matchMedia("(prefers-reduced-motion: reduce)").matches ||
        keys.every(key => start[key] === target[key])) {
      commit(target);
      finish?.();
      return;
    }
    const cursor = { progress: 0 };
    tween.current = animate(cursor, {
      progress: 1,
      duration,
      ease: options.ease ?? "inOutSine",
      onUpdate: () => {
        const frame = { ...start };
        for (const key of keys) {
          frame[key] = (start[key] + (target[key] - start[key]) * cursor.progress) as State[typeof key];
        }
        commit(frame);
      },
      onComplete: () => {
        tween.current = null;
        commit(target);
        finish?.();
      },
    });
  }

  function animateTo(update: Partial<State>, options?: DemoTransition) {
    pause();
    currentStep.current = -1;
    setStep(-1);
    transition({ ...live.current, ...update }, options);
  }

  function visit(index: number, finish?: () => void) {
    const preset = steps[index];
    if (!preset) return;
    currentStep.current = index;
    setStep(index);
    transition({ ...defaults.current, ...preset.values }, preset, finish);
  }

  function goToStep(index: number) {
    pause();
    visit(index);
  }

  function play() {
    if (!steps.length) return;
    cancelMotion();
    setPlaying(true);
    const last = steps.length - 1;
    const index = Math.min(last, Math.max(0, currentStep.current));
    const target = { ...defaults.current, ...steps[index].values };
    const atEnd = index === last && (Object.keys(target) as (keyof State)[]).every(key => target[key] === live.current[key]);
    const run = (next: number) => {
      delay.current = null;
      visit(next, () => {
        if (next === last) setPlaying(false);
        else delay.current = window.setTimeout(() => run(next + 1), steps[next].hold ?? 1000);
      });
    };
    run(atEnd ? 0 : index);
  }

  function reset() {
    pause();
    currentStep.current = steps.length ? 0 : -1;
    setStep(currentStep.current);
    commit({ ...defaults.current, ...steps[0]?.values });
  }

  const host = useContext(DemoPlaybackContext);
  const playback = useRef<DemoPlayback>({ play, pause, reset, goToStep, steps });
  playback.current = { play, pause, reset, goToStep, steps };
  useEffect(() => host?.(playback), [host]);

  return { values, setValues, animateTo, steps, step, playing, goToStep, play, pause, reset };
}
