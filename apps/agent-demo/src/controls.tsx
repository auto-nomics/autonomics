import { useId, type ReactNode } from "react";

type DemoProps = { title: ReactNode; description?: ReactNode; children: ReactNode };

export function Demo({ title, description, children }: DemoProps) {
  const id = useId();
  return (
    <article className="ad-demo" aria-labelledby={id}>
      <header className="ad-heading">
        <h1 id={id}>{title}</h1>
        {description && <p>{description}</p>}
      </header>
      {children}
    </article>
  );
}

export function Panel({ title, children, className }: { title?: ReactNode; children: ReactNode; className?: string }) {
  const id = useId();
  return (
    <section className={["ad-panel", className].filter(Boolean).join(" ")} aria-labelledby={title ? id : undefined}>
      {title && <h2 id={id}>{title}</h2>}
      {children}
    </section>
  );
}

const number = new Intl.NumberFormat(undefined, { maximumFractionDigits: 2 });

export type SliderProps = {
  label: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  onChange: (value: number) => void;
  format?: (value: number) => string;
};

export function Slider({ label, value, min, max, step, onChange, format = value => number.format(value) }: SliderProps) {
  const id = useId();
  const shown = format(value);
  return (
    <div className="ad-slider">
      <div>
        <label htmlFor={id}>{label}</label>
        <output htmlFor={id} aria-hidden="true">{shown}</output>
      </div>
      <input id={id} type="range" min={min} max={max} step={step ?? "any"} value={value}
        aria-valuetext={shown} onChange={event => onChange(event.currentTarget.valueAsNumber)} />
    </div>
  );
}

export function Readout({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="ad-readout">
      <span>{label}</span>
      <strong>{children}</strong>
    </div>
  );
}

const englishLabels = { steps: "Steps", play: "Play", pause: "Pause", reset: "Reset" };

export type StepControlsProps = {
  demo: {
    steps: readonly { title: string; description?: string }[];
    step: number;
    playing: boolean;
    goToStep: (index: number) => void;
    play: () => void;
    pause: () => void;
    reset: () => void;
  };
  labels?: Partial<typeof englishLabels>;
};

export function StepControls({ demo, labels }: StepControlsProps) {
  const text = { ...englishLabels, ...labels };
  return (
    <div className="ad-timeline">
      <div className="ad-timeline-bar">
        <div className="ad-steps" role="group" aria-label={text.steps}>
          {demo.steps.map(({ title }, index) => (
            <button key={index} type="button" aria-pressed={demo.step === index} onClick={() => demo.goToStep(index)}>
              {title}
            </button>
          ))}
        </div>
        <div className="ad-playback">
          {demo.steps.length > 1 && (
            <button type="button" onClick={demo.playing ? demo.pause : demo.play}>
              {demo.playing ? text.pause : text.play}
            </button>
          )}
          <button type="button" onClick={demo.reset}>{text.reset}</button>
        </div>
      </div>
      {demo.steps[demo.step]?.description && <p className="ad-step-description" aria-live="polite">{demo.steps[demo.step].description}</p>}
    </div>
  );
}
