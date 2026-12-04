import { useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useTheme } from "@/hooks/use-theme";
import { curveColor, curveDashed, drawPlot } from "./plot";
import { parseMathSpec, type MathVisualization, type PlotSpec } from "./spec";

function PlotCanvas({ plot, values, format, label, descriptionId }: {
  plot: PlotSpec;
  values: ReadonlyMap<string, number>;
  format: (value: number) => string;
  label: string;
  descriptionId: string;
}) {
  const ref = useRef<HTMLCanvasElement>(null);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const { resolved: theme } = useTheme();
  useLayoutEffect(() => {
    const canvas = ref.current!;
    const measure = () => {
      const { clientWidth: width, clientHeight: height } = canvas;
      setSize(previous => previous.width === width && previous.height === height ? previous : { width, height });
    };
    const observer = new ResizeObserver(measure);
    observer.observe(canvas);
    measure();
    return () => observer.disconnect();
  }, []);
  useLayoutEffect(() => {
    if (ref.current) drawPlot(ref.current, size.width, size.height, plot, values, format);
  }, [size, plot, values, format, theme]);
  return <canvas ref={ref} role="img" aria-label={label} aria-describedby={descriptionId}
    className="block h-[clamp(12rem,35vw,19rem)] w-full rounded-md bg-background" />;
}

function Plot({ title, plot }: { title: string; plot: PlotSpec }) {
  const { t, i18n } = useTranslation("agent");
  const id = useId();
  const defaults = useMemo(() => new Map(plot.sliders.map(slider => [slider.name, slider.initial])), [plot]);
  const [values, setValues] = useState(defaults);
  const language = i18n.resolvedLanguage;
  const format = useMemo(() => {
    const numbers = new Intl.NumberFormat(language, { maximumSignificantDigits: 8 });
    return (value: number) => {
      if (!Number.isFinite(value)) return "";
      const magnitude = Math.abs(value);
      if (magnitude > 0 && (magnitude < 1e-4 || magnitude >= 1e6)) return value.toExponential(4);
      return numbers.format(value === 0 ? 0 : value);
    };
  }, [language]);
  const changed = plot.sliders.some(slider => values.get(slider.name) !== slider.initial);
  const showGraph = plot.curves.length > 0 || plot.points.length > 0;
  const valueLabel = (value: number) => format(value) || t("mathVisualization.undefined");

  return (
    <figure aria-labelledby={id} className="min-w-0 space-y-3 rounded-lg border bg-card p-3 sm:p-4">
      <figcaption className="flex items-center justify-between gap-3">
        <span id={id} className="min-w-0 break-words text-sm font-semibold">{title}</span>
        {plot.sliders.length > 0 && (
          <Button type="button" variant="outline" size="xs" disabled={!changed} onClick={() => setValues(defaults)}>
            {t("mathVisualization.reset")}
          </Button>
        )}
      </figcaption>
      {showGraph && (
        <>
          <PlotCanvas plot={plot} values={values} format={format} label={t("mathVisualization.plot", { title })} descriptionId={id + "-data"} />
          <ul id={id + "-data"} className="flex flex-wrap gap-x-4 gap-y-1 text-xs leading-relaxed">
            {plot.curves.map((curve, index) => (
              <li key={index} className="flex min-w-0 items-baseline gap-2">
                <span aria-hidden className="w-4 shrink-0 self-center border-t-2" style={{
                  borderColor: "var(" + curveColor(index) + ")",
                  borderTopStyle: curveDashed(index) ? "dashed" : "solid",
                }} />
                <span className="min-w-0 break-words">{curve.label} <code className="text-muted-foreground">{curve.kind === "function" ? "y = " : ""}{curve.source}</code></span>
              </li>
            ))}
            {plot.points.map((point, index) => {
              const [x, y] = point.coordinates;
              return <li key={"point-" + index} className="min-w-0 break-words">
                <span aria-hidden className="mr-2 inline-block size-1.5 rounded-full bg-foreground" />
                {point.label} <span className="tabular-nums text-muted-foreground">({valueLabel(x(values))}, {valueLabel(y(values))})</span>
              </li>;
            })}
          </ul>
        </>
      )}
      {plot.sliders.length > 0 && (
        <div className="grid gap-3 border-t pt-3 sm:grid-cols-2">
          {plot.sliders.map(slider => {
            const sliderId = id + "-" + slider.name;
            const value = values.get(slider.name) ?? slider.initial;
            return (
              <div key={slider.name} className="min-w-0 space-y-1">
                <div className="flex justify-between gap-2 text-xs">
                  <label htmlFor={sliderId} className="min-w-0 break-words font-medium">{slider.label}</label>
                  <span aria-hidden className="shrink-0 tabular-nums text-muted-foreground">{format(value)}</span>
                </div>
                <input id={sliderId} type="range" className="block w-full accent-primary" min={slider.min} max={slider.max}
                  step={slider.step} value={value} aria-valuetext={format(value)}
                  onChange={event => {
                    const next = event.currentTarget.valueAsNumber;
                    setValues(previous => new Map(previous).set(slider.name, next));
                  }} />
              </div>
            );
          })}
        </div>
      )}
      {plot.readouts.length > 0 && (
        <dl className="flex flex-wrap gap-x-6 gap-y-2 border-t pt-3 text-sm" aria-live="polite">
          {plot.readouts.map((readout, index) => (
            <div key={index} className="min-w-0 break-words">
              <dt className="text-xs text-muted-foreground">{readout.label}</dt>
              <dd className="font-medium tabular-nums">{valueLabel(readout.expression(values))}</dd>
            </div>
          ))}
        </dl>
      )}
    </figure>
  );
}

const titleLine = /^[ \t]*title[ \t]+"([^"\r\n]{1,120})"[ \t]*(?=\r?\n|$)/;

export function MathVisualizationBlock({ source }: { source: string }) {
  const { t } = useTranslation("agent");
  const title = titleLine.exec(source);
  return <MathVisualizationView visualization={{
    title: title?.[1].trim() || t("mathVisualization.defaultTitle"),
    // Retain the line break so errors point to the corresponding fence line.
    spec: source.slice(title?.[0].length ?? 0).trimEnd(),
  }} />;
}

export function MathVisualizationView({ visualization }: { visualization: MathVisualization }) {
  const { t } = useTranslation("agent");
  const { spec, title } = visualization;
  const result = useMemo(() => parseMathSpec(spec), [spec]);
  if ("plot" in result) return <Plot key={spec} title={title} plot={result.plot} />;
  const detail = t("mathVisualization.errors." + result.problem);
  return (
    <section className="min-w-0 space-y-2 rounded-lg border p-3 text-sm" aria-label={title}>
      <p role="alert">{result.line ? t("mathVisualization.lineError", { line: result.line, detail }) : detail}</p>
      <details>
        <summary className="cursor-pointer text-xs text-muted-foreground">{t("mathVisualization.source")}</summary>
        <pre className="mt-1 whitespace-pre-wrap break-words text-xs">{spec}</pre>
      </details>
    </section>
  );
}
