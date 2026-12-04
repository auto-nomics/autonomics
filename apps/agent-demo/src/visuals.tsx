import {
  axisBottom, axisLeft, curveLinearClosed, line, scaleLinear, select,
} from "d3";
import { useId, useLayoutEffect, useMemo, useRef, useState, type ComponentPropsWithoutRef, type ReactNode } from "react";

export type Point = readonly [x: number, y: number];

type StageProps = Omit<ComponentPropsWithoutRef<"svg">, "width" | "height" | "viewBox"> & {
  width: number;
  height: number;
  label: string;
};

export function Stage({ width, height, label, className, ...props }: StageProps) {
  return <svg role="img" {...props} aria-label={label} viewBox={`0 0 ${width} ${height}`}
    className={["ad-stage", className].filter(Boolean).join(" ")} />;
}

export function Arrow({ stroke = "currentColor", ...props }: Omit<ComponentPropsWithoutRef<"line">, "markerEnd">) {
  const marker = "ad-arrow-" + useId().replace(/[^a-z0-9-]/gi, "");
  return (
    <g>
      <defs>
        <marker id={marker} viewBox="0 0 10 10" refX="9.5" refY="5" markerWidth="10" markerHeight="10"
          markerUnits="userSpaceOnUse" orient="auto">
          <path d="M0 0 L10 5 L0 10 Z" fill={stroke} />
        </marker>
      </defs>
      <line stroke={stroke} strokeWidth={2} {...props} markerEnd={`url(#${marker})`} />
    </g>
  );
}

type ShapePathProps = Omit<ComponentPropsWithoutRef<"path">, "d"> & { points: readonly Point[]; closed?: boolean };

export function ShapePath({ points, closed = false, ...props }: ShapePathProps) {
  const path = line<Point>().defined(([x, y]) => Number.isFinite(x) && Number.isFinite(y));
  if (closed) path.curve(curveLinearClosed);
  return <path fill="none" {...props} d={path(points) ?? undefined} />;
}

export type PlotSeries = {
  label: string;
  color?: string;
  dashed?: boolean;
} & ({ sample: (x: number) => number } | { points: readonly Point[] });

export type PlotProps = {
  label: string;
  xDomain: Point;
  yDomain: Point;
  series: readonly PlotSeries[];
  height?: number;
  xLabel?: string;
  yLabel?: string;
  children?: ReactNode;
};

const tones = [
  "var(--ad-cyan, #63bafa)",
  "var(--ad-mint, #5cdbb5)",
  "var(--ad-amber, #f3bc70)",
  "var(--ad-violet, #b99bff)",
];
const plotColor = (series: PlotSeries, index: number) => series.color ?? tones[index % tones.length];

/** Responsive Cartesian plot with static D3 axes and declarative React series. */
export function Plot({ label, xDomain, yDomain, series, height = 300, xLabel, yLabel, children }: PlotProps) {
  const host = useRef<HTMLDivElement>(null);
  const xAxis = useRef<SVGGElement>(null);
  const yAxis = useRef<SVGGElement>(null);
  const grid = useRef<SVGGElement>(null);
  const clip = "ad-plot-" + useId().replace(/[^a-z0-9-]/gi, "");
  const [width, setWidth] = useState(640);
  useLayoutEffect(() => {
    const element = host.current;
    if (!element) return;
    const measure = () => {
      if (element.clientWidth) setWidth(Math.max(260, element.clientWidth));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const left = 36;
  const right = width - 18;
  const top = yLabel ? 24 : 12;
  const bottom = height - (xLabel ? 45 : 30);
  const [xMin, xMax] = xDomain;
  const [yMin, yMax] = yDomain;
  const xScale = useMemo(() => scaleLinear([xMin, xMax], [left, right]), [xMin, xMax, right]);
  const yScale = useMemo(() => scaleLinear([yMin, yMax], [bottom, top]), [yMin, yMax, bottom, top]);
  const xTicks = width < 420 ? 4 : 8;
  useLayoutEffect(() => {
    if (xAxis.current) select(xAxis.current).call(axisBottom(xScale).ticks(xTicks).tickSizeOuter(0));
    if (yAxis.current) select(yAxis.current).call(axisLeft(yScale).ticks(5).tickSizeOuter(0));
    if (grid.current) select(grid.current).call(axisLeft(yScale).ticks(5).tickSize(-(right - left)).tickFormat(() => ""));
  }, [xScale, yScale, xTicks, right]);

  const path = line<Point>()
    .defined(([x, y]) => Number.isFinite(x) && Number.isFinite(y))
    .x(([x]) => xScale(x))
    .y(([, y]) => Math.max(-1e5, Math.min(1e5, yScale(y))));
  const sampleCount = Math.min(600, Math.max(128, Math.floor(width / 2)));

  return (
    <div ref={host} className="ad-plot">
      <Stage width={width} height={height} label={label}>
        <defs><clipPath id={clip}><rect x={left} y={top} width={right - left} height={bottom - top} /></clipPath></defs>
        <g ref={grid} className="ad-grid" transform={`translate(${left},0)`} />
        <g ref={xAxis} className="ad-axis" transform={`translate(0,${bottom})`} />
        <g ref={yAxis} className="ad-axis" transform={`translate(${left},0)`} />
        {xLabel && <text className="ad-axis-label" x={right} y={height - 6} textAnchor="end">{xLabel}</text>}
        {yLabel && <text className="ad-axis-label" x={left} y={12}>{yLabel}</text>}
        <g clipPath={`url(#${clip})`}>
          {series.map((item, index) => {
            const points = "sample" in item
              ? Array.from({ length: sampleCount + 1 }, (_, sample): Point => {
                  const x = xMin + (xMax - xMin) * sample / sampleCount;
                  return [x, item.sample(x)];
                })
              : item.points;
            return (
              <path key={index} aria-label={item.label} d={path(points) ?? undefined} fill="none"
                stroke={plotColor(item, index)} strokeWidth={item.dashed ? 1.7 : 2.6}
                strokeDasharray={item.dashed ? "5 5" : undefined} strokeLinejoin="round" />
            );
          })}
        </g>
        {children}
      </Stage>
      <ul className="ad-legend" aria-label={label}>
        {series.map((item, index) => (
          <li key={index}><span aria-hidden="true" style={{
            color: plotColor(item, index), borderTopStyle: item.dashed ? "dashed" : "solid",
          }} />{item.label}</li>
        ))}
      </ul>
    </div>
  );
}
