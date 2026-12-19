export type Point = { x: number; y: number };
type Shape = "pen" | "highlight" | "arrow" | "rectangle" | "ellipse";
export type Mark = {
  kind: Shape | "note" | "text";
  points: Point[];
  color: string;
  text?: string;
  number?: number;
};
export type ImageSize = { width: number; height: number };

function trace(mark: Mark, unit: number) {
  const start = mark.points[0];
  const end = mark.points.at(-1)!;
  const path = new Path2D();
  path.moveTo(start.x, start.y);
  switch (mark.kind) {
    case "pen":
    case "highlight":
      for (const point of mark.points) path.lineTo(point.x, point.y);
      if (mark.points.length === 1) path.lineTo(start.x + 0.01, start.y);
      break;
    case "arrow": {
      path.lineTo(end.x, end.y);
      const angle = Math.atan2(end.y - start.y, end.x - start.x);
      const length = Math.min(unit * 4, Math.hypot(end.x - start.x, end.y - start.y) * 0.5);
      for (const offset of [-0.55, 0.55]) {
        path.moveTo(end.x, end.y);
        path.lineTo(end.x - length * Math.cos(angle + offset), end.y - length * Math.sin(angle + offset));
      }
      break;
    }
    case "rectangle":
      path.rect(start.x, start.y, end.x - start.x, end.y - start.y);
      break;
    case "ellipse":
      path.ellipse(
        (start.x + end.x) / 2, (start.y + end.y) / 2,
        Math.abs(end.x - start.x) / 2, Math.abs(end.y - start.y) / 2, 0, 0, 2 * Math.PI,
      );
      break;
  }
  return path;
}

function markUnit(size: ImageSize) {
  return Math.max(0.5, Math.max(size.width, size.height) / 230);
}

function labelBounds(ctx: CanvasRenderingContext2D, mark: Mark, unit: number, size: ImageSize) {
  ctx.font = `600 ${unit * 4}px system-ui, sans-serif`;
  const { x, y } = mark.points[0];
  const width = Math.min(size.width, ctx.measureText(mark.text ?? "").width + 2 * unit);
  const height = 6 * unit;
  return { x: Math.max(0, Math.min(x, size.width - width)), y: Math.max(0, Math.min(y, size.height - height)), width, height };
}

function pinCenter(mark: Mark, unit: number, size: ImageSize) {
  const radius = 3 * unit;
  return {
    x: Math.max(radius, Math.min(mark.points[0].x, size.width - radius)),
    y: Math.max(radius, Math.min(mark.points[0].y, size.height - radius)),
  };
}

export function drawMarks(ctx: CanvasRenderingContext2D, marks: Mark[], size: ImageSize, selected?: Mark) {
  const unit = markUnit(size);
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  for (const mark of marks) {
    ctx.save();
    ctx.fillStyle = mark.color;
    ctx.strokeStyle = mark.color;
    if (mark.kind === "note") {
      const { x, y } = pinCenter(mark, unit, size);
      ctx.beginPath();
      ctx.arc(x, y, 3 * unit, 0, 2 * Math.PI);
      ctx.fill();
      ctx.strokeStyle = "white";
      ctx.lineWidth = unit * 0.4;
      ctx.stroke();
      ctx.fillStyle = "#101116";
      ctx.font = `700 ${3 * unit}px system-ui, sans-serif`;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(String(mark.number), x, y);
    } else if (mark.kind === "text") {
      const box = labelBounds(ctx, mark, unit, size);
      ctx.fillStyle = "#15161c";
      ctx.fillRect(box.x, box.y, box.width, box.height);
      ctx.fillStyle = mark.color;
      ctx.textBaseline = "middle";
      ctx.fillText(mark.text ?? "", box.x + unit, box.y + box.height / 2, Math.max(1, box.width - 2 * unit));
    } else {
      const highlight = mark.kind === "highlight";
      ctx.lineWidth = unit * (highlight ? 5 : 1.15);
      ctx.globalAlpha = highlight ? 0.4 : 1;
      if (!highlight) {
        ctx.shadowColor = "#000a";
        ctx.shadowBlur = unit * 0.75;
      }
      ctx.stroke(trace(mark, unit));
    }
    if (mark === selected) {
      ctx.globalAlpha = 1;
      ctx.shadowColor = "#000";
      ctx.shadowBlur = unit;
      ctx.strokeStyle = "#fff";
      ctx.lineWidth = unit * 0.7;
      ctx.setLineDash([unit * 1.5, unit]);
      if (mark.kind === "note") {
        const center = pinCenter(mark, unit, size);
        ctx.beginPath();
        ctx.arc(center.x, center.y, 4 * unit, 0, 2 * Math.PI);
        ctx.stroke();
      } else if (mark.kind === "text") {
        const box = labelBounds(ctx, mark, unit, size);
        ctx.strokeRect(box.x, box.y, box.width, box.height);
      } else {
        ctx.stroke(trace(mark, unit));
      }
    }
    ctx.restore();
  }
}

export function hitMark(ctx: CanvasRenderingContext2D, marks: Mark[], point: Point, size: ImageSize) {
  const unit = markUnit(size);
  ctx.save();
  ctx.lineWidth = 6 * unit;
  ctx.lineCap = "round";
  const contains = (mark: Mark) => {
    if (mark.kind === "note") {
      const center = pinCenter(mark, unit, size);
      return Math.hypot(point.x - center.x, point.y - center.y) <= 4 * unit;
    }
    if (mark.kind === "text") {
      const box = labelBounds(ctx, mark, unit, size);
      return point.x >= box.x && point.x <= box.x + box.width && point.y >= box.y && point.y <= box.y + box.height;
    }
    return ctx.isPointInStroke(trace(mark, unit), point.x, point.y);
  };
  let index = marks.length - 1;
  while (index >= 0 && !contains(marks[index])) index--;
  ctx.restore();
  return index;
}
