import type { Curve, Interval, PlotSpec } from "./spec";

export const curveColor = (index: number) => "--chart-" + (index % 5 + 1);
export const curveDashed = (index: number) => index % 2 === 1;

type Point = { x: number; y: number };
type Screen = { left: number; top: number; width: number; height: number };
const sampleCount = 384;
const along = ({ min, max }: Interval, fraction: number) => min + (max - min) * fraction;
const normalize = ({ min, max }: Interval, value: number) =>
  Math.max(-1e4, Math.min(1e4, (value - min) / (max - min)));

function screenFor(width: number, height: number, plot: PlotSpec): Screen {
  const screen = { left: 52, top: 22, width: width - 72, height: height - 66 };
  if (!plot.equalAspect) return screen;
  const horizontal = plot.x.max - plot.x.min;
  const vertical = plot.y.max - plot.y.min;
  const fittedWidth = Math.min(screen.width, screen.height * (horizontal / vertical));
  const fittedHeight = Math.min(screen.height, screen.width * (vertical / horizontal));
  return {
    left: screen.left + (screen.width - fittedWidth) / 2,
    top: screen.top + (screen.height - fittedHeight) / 2,
    width: fittedWidth,
    height: fittedHeight,
  };
}

function plotCurve(
  context: CanvasRenderingContext2D,
  curve: Curve,
  plot: PlotSpec,
  project: (x: number, y: number) => Point | undefined,
  values: Map<string, number>,
  screen: Screen,
) {
  const sample = (fraction: number) => {
    if (curve.kind === "function") {
      const x = along(plot.x, fraction);
      values.set("x", x);
      return project(x, curve.y(values));
    }
    values.set("t", along(curve.domain, fraction));
    const [x, y] = curve.coordinates;
    return project(x(values), y(values));
  };
  const distance = (a: Point, b: Point) => Math.hypot((a.x - b.x) / screen.width, (a.y - b.y) / screen.height);
  let previous: Point | undefined;
  context.beginPath();
  for (let step = 0; step <= sampleCount; step += 1) {
    const next = sample(step / sampleCount);
    if (next) {
      let connected = previous !== undefined;
      // Check jumps near poles without discarding steep, continuous lines.
      if (previous && distance(previous, next) > 0.4) {
        const middle = sample((step - 0.5) / sampleCount);
        const chord = { x: (previous.x + next.x) / 2, y: (previous.y + next.y) / 2 };
        connected = !!middle && distance(middle, chord) < 0.12;
      }
      if (connected) context.lineTo(next.x, next.y);
      else context.moveTo(next.x, next.y);
    }
    previous = next;
  }
  context.stroke();
}

export function drawPlot(
  canvas: HTMLCanvasElement,
  width: number,
  height: number,
  plot: PlotSpec,
  values: ReadonlyMap<string, number>,
  format: (value: number) => string,
) {
  if (width < 100 || height < 80) return;
  const scale = Math.min(window.devicePixelRatio || 1, 2);
  const pixelWidth = Math.round(width * scale);
  const pixelHeight = Math.round(height * scale);
  if (canvas.width !== pixelWidth) canvas.width = pixelWidth;
  if (canvas.height !== pixelHeight) canvas.height = pixelHeight;
  const context = canvas.getContext("2d");
  if (!context) return;
  context.setTransform(scale, 0, 0, scale, 0, 0);
  context.clearRect(0, 0, width, height);
  const screen = screenFor(width, height, plot);
  if (screen.width < 1 || screen.height < 1) return;
  const { left, top } = screen;
  const right = left + screen.width;
  const bottom = top + screen.height;
  const mapX = (x: number) => left + normalize(plot.x, x) * screen.width;
  const mapY = (y: number) => bottom - normalize(plot.y, y) * screen.height;
  const project = (x: number, y: number) => Number.isFinite(x) && Number.isFinite(y) ?
    { x: mapX(x), y: mapY(y) } : undefined;

  const styles = getComputedStyle(canvas);
  const color = (name: string) => styles.getPropertyValue(name).trim();
  context.font = "11px " + styles.fontFamily;
  context.lineWidth = 1;
  context.lineCap = "butt";
  context.lineJoin = "miter";
  context.setLineDash([]);
  context.strokeStyle = color("--border");
  context.fillStyle = color("--muted-foreground");
  context.beginPath();
  const tickCount = screen.width < 290 ? 3 : 5;
  for (let tick = 0; tick <= tickCount; tick += 1) {
    const fraction = tick / tickCount;
    const x = left + fraction * screen.width;
    const y = bottom - fraction * screen.height;
    context.moveTo(x, top);
    context.lineTo(x, bottom);
    context.moveTo(left, y);
    context.lineTo(right, y);
    context.textAlign = "center";
    context.textBaseline = "top";
    context.fillText(format(along(plot.x, fraction)), x, bottom + 5, screen.width / tickCount);
    context.textAlign = "right";
    context.textBaseline = "middle";
    context.fillText(format(along(plot.y, fraction)), left - 6, y, Math.min(left - 8, 62));
  }
  context.stroke();

  context.fillStyle = color("--foreground");
  context.textBaseline = "bottom";
  context.textAlign = "left";
  context.fillText(plot.y.label, left, top - 6, screen.width);
  context.textAlign = "right";
  context.fillText(plot.x.label, right, bottom + 36, screen.width);
  context.strokeStyle = color("--muted-foreground");
  context.beginPath();
  if (plot.x.min < 0 && plot.x.max > 0) {
    context.moveTo(mapX(0), top);
    context.lineTo(mapX(0), bottom);
  }
  if (plot.y.min < 0 && plot.y.max > 0) {
    context.moveTo(left, mapY(0));
    context.lineTo(right, mapY(0));
  }
  context.stroke();

  context.save();
  context.beginPath();
  context.rect(left, top, screen.width, screen.height);
  context.clip();
  context.lineWidth = 2;
  context.lineCap = "round";
  context.lineJoin = "round";
  const samples = new Map(values);
  for (const [index, curve] of plot.curves.entries()) {
    context.strokeStyle = color(curveColor(index));
    context.setLineDash(curveDashed(index) ? [7, 4] : []);
    plotCurve(context, curve, plot, project, samples, screen);
  }
  context.fillStyle = color("--foreground");
  context.textBaseline = "middle";
  for (const point of plot.points) {
    const [x, y] = point.coordinates;
    const position = project(x(values), y(values));
    if (!position || position.x < left || position.x > right || position.y < top || position.y > bottom) continue;
    context.beginPath();
    context.arc(position.x, position.y, 4.5, 0, 2 * Math.PI);
    context.fill();
    const roomOnRight = right - position.x > screen.width / 2;
    context.textAlign = roomOnRight ? "left" : "right";
    context.fillText(point.label, position.x + (roomOnRight ? 9 : -9), position.y - 9, screen.width / 2);
  }
  context.restore();
}
