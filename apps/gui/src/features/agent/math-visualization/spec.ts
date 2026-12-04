import { compileExpression, isReservedVariable, type Expression } from "./expression";

export const maxSpecLength = 8192;
export const maxTitleLength = 120;
export type MathVisualization = { title: string; spec: string };

export function readLegacyMathVisualization(content: string): MathVisualization | undefined {
  if (!content.startsWith("{") || content.length > maxSpecLength * 6 + 1024) return;
  try {
    const payload = JSON.parse(content);
    if (payload?.type !== "autonomics.math_plot" || payload.version !== 1) return;
    const { title, spec } = payload;
    if (typeof title === "string" && title.trim() && [...title].length <= maxTitleLength &&
        typeof spec === "string" && spec.trim() && new TextEncoder().encode(spec).length <= maxSpecLength) {
      return { title, spec };
    }
  } catch {
    // Most tool results are plain text or a different JSON payload.
  }
}

export type Interval = { min: number; max: number };
type Axis = Interval & { label: string };
type Slider = Interval & { name: string; label: string; step: number; initial: number };
type Coordinates = [Expression, Expression];
type DisplayItem = { label: string; source: string };
export type Curve = DisplayItem & (
  { kind: "function"; y: Expression } |
  { kind: "parametric"; domain: Interval; coordinates: Coordinates }
);
export type PlotSpec = {
  x: Axis;
  y: Axis;
  equalAspect: boolean;
  sliders: Slider[];
  curves: Curve[];
  points: (DisplayItem & { coordinates: Coordinates })[];
  readouts: (DisplayItem & { expression: Expression })[];
};

type Problem = "size" | "axis" | "aspect" | "slider" | "expression" | "statement" | "empty";
type ParseResult = { plot: PlotSpec } | { problem: Problem; line?: number };
const labelPattern = /"([^"]{1,100})"/;
const noVariables = new Set<string>();
const noValues = new Map<string, number>();

function literal(source: string): number {
  return compileExpression(source, noVariables)?.(noValues) ?? Number.NaN;
}

function interval(bounds: string[]): Interval | undefined {
  if (bounds.length !== 2) return;
  const [min, max] = bounds.map(literal);
  if (max > min && Number.isFinite(max - min)) return { min, max };
}

function coordinates(source: string, variables: ReadonlySet<string>): Coordinates | undefined {
  const pair = source.split(",");
  if (pair.length !== 2) return;
  const x = compileExpression(pair[0].trim(), variables);
  const y = compileExpression(pair[1].trim(), variables);
  if (x && y) return [x, y];
}

export function parseMathSpec(source: string): ParseResult {
  const lines = source.split(/\r?\n/);
  if (source.length > maxSpecLength || lines.length > 80) return { problem: "size" };
  const plot: PlotSpec = {
    x: { min: -5, max: 5, label: "x" },
    y: { min: -5, max: 5, label: "y" },
    equalAspect: false, sliders: [], curves: [], points: [], readouts: [],
  };
  const variables = new Set<string>();
  for (const [index, rawLine] of lines.entries()) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) continue;
    const fail = (problem: Problem): ParseResult => ({ problem, line: index + 1 });
    const match = line.match(/^([a-z]+)\s+(.+)$/);
    if (!match) return fail("statement");
    const [, command, args] = match;
    if (command === "x" || command === "y" || command === "slider") {
      const label = args.match(labelPattern);
      const bounds = (label ? args.slice(0, label.index).trim() : args).split(/\s+/);
      if (label && !args.endsWith(label[0])) return fail("statement");
      if (command === "x" || command === "y") {
        const range = interval(bounds);
        if (!range) return fail("axis");
        plot[command] = { ...range, label: label?.[1] ?? command };
        continue;
      }
      const [name, min, max, stepText, initialText] = bounds;
      if (bounds.length !== 5 || !/^[A-Za-z][A-Za-z0-9_]{0,23}$/.test(name) ||
          isReservedVariable(name) || variables.has(name)) return fail("slider");
      const range = interval([min, max]);
      const step = literal(stepText);
      const initial = literal(initialText);
      if (!range || !(step > 0) || step > range.max - range.min ||
          !(initial >= range.min && initial <= range.max)) return fail("slider");
      const steps = (range.max - range.min) / step;
      const initialStep = (initial - range.min) / step;
      if (steps > 1e8 || Math.abs(initialStep - Math.round(initialStep)) > 1e-7) return fail("slider");
      variables.add(name);
      plot.sliders.push({ ...range, name, label: label?.[1] ?? name, step, initial });
      continue;
    }

    if (command === "aspect") {
      if (args !== "equal") return fail("aspect");
      plot.equalAspect = true;
      continue;
    }

    const label = args.match(labelPattern);
    const assignment = label && label.index === 0 && args.slice(label[0].length).match(/^([^=]*)=\s*(.+)$/);
    if (!label || !assignment) return fail("statement");
    const [, options, formula] = assignment;
    const item = { label: label[1], source: formula.trim() };
    if (command === "parametric") {
      const domain = interval(options.trim().split(/\s+/));
      const pair = coordinates(item.source, new Set([...variables, "t"]));
      if (!domain || !pair) return fail("expression");
      plot.curves.push({ ...item, kind: "parametric", domain, coordinates: pair });
      continue;
    }
    if (options.trim()) return fail("statement");
    if (command === "curve") {
      const y = compileExpression(item.source, new Set([...variables, "x"]));
      if (!y) return fail("expression");
      plot.curves.push({ ...item, kind: "function", y });
    } else if (command === "point") {
      const pair = coordinates(item.source, variables);
      if (!pair) return fail("expression");
      plot.points.push({ ...item, coordinates: pair });
    } else if (command === "readout") {
      const expression = compileExpression(item.source, variables);
      if (!expression) return fail("expression");
      plot.readouts.push({ ...item, expression });
    } else return fail("statement");
  }
  if (plot.sliders.length > 6 || plot.curves.length > 6 || plot.points.length > 8 || plot.readouts.length > 8) {
    return { problem: "size" };
  }
  if (!plot.curves.length && !plot.points.length && !plot.readouts.length) return { problem: "empty" };
  return { plot };
}
