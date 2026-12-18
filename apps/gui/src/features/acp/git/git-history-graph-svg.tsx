// SVG commit graph row, ported from VS Code's
// `renderSCMHistoryItemGraph` in `scmHistory.ts` (swimlane height 22,
// swimlane width 11, curve radius 5, node radius 4, outer stroke 2).
import type { ReactNode } from "react";
import type { GitGraphColorId, GitHistoryItemViewModel } from "./git-history-graph";
import {
  getHistoryItemColor,
  getHistoryItemLaneIndex,
} from "./git-history-graph";

export const SWIMLANE_HEIGHT = 22;
export const SWIMLANE_WIDTH = 11;
const SWIMLANE_CURVE_RADIUS = 5;
const CIRCLE_RADIUS = 4;
const CIRCLE_STROKE_WIDTH = 2;

export function graphColor(color: GitGraphColorId): string {
  return `var(--${color})`;
}

function GraphPath(props: {
  d: string;
  color: GitGraphColorId;
  strokeWidth?: number;
}) {
  return (
    <path
      d={props.d}
      fill="none"
      stroke={graphColor(props.color)}
      strokeWidth={props.strokeWidth ?? 1}
      strokeLinecap="round"
    />
  );
}

export function AcpGitHistoryGraphSvg(props: { viewModel: GitHistoryItemViewModel }) {
  const { viewModel } = props;
  const historyItem = viewModel.historyItem;
  const inputSwimlanes = viewModel.inputSwimlanes;
  const outputSwimlanes = viewModel.outputSwimlanes;

  // Find the history item in the input swimlanes.
  const inputIndex = inputSwimlanes.findIndex((node) => node.id === historyItem.id);
  const circleIndex = getHistoryItemLaneIndex(viewModel);
  const circleColor = getHistoryItemColor(viewModel);

  const paths: ReactNode[] = [];
  let outputSwimlaneIndex = 0;

  for (let index = 0; index < inputSwimlanes.length; index += 1) {
    const color = inputSwimlanes[index]!.color;
    // Current commit.
    if (inputSwimlanes[index]!.id === historyItem.id) {
      if (index !== circleIndex) {
        // Base commit: draw / and -.
        paths.push(
          <GraphPath
            key={`base-${index}`}
            color={color}
            d={[
              `M ${SWIMLANE_WIDTH * (index + 1)} 0`,
              `A ${SWIMLANE_WIDTH} ${SWIMLANE_WIDTH} 0 0 1 ${SWIMLANE_WIDTH * index} ${SWIMLANE_WIDTH}`,
              `H ${SWIMLANE_WIDTH * (circleIndex + 1)}`,
            ].join(" ")}
          />,
        );
      } else {
        outputSwimlaneIndex += 1;
      }
    } else if (
      outputSwimlaneIndex < outputSwimlanes.length &&
      inputSwimlanes[index]!.id === outputSwimlanes[outputSwimlaneIndex]!.id
    ) {
      if (index === outputSwimlaneIndex) {
        // Draw |.
        paths.push(
          <GraphPath
            key={`line-${index}`}
            color={color}
            d={`M ${SWIMLANE_WIDTH * (index + 1)} 0 V ${SWIMLANE_HEIGHT}`}
          />,
        );
      } else {
        // Draw |, /, -, /, |.
        paths.push(
          <GraphPath
            key={`bend-${index}`}
            color={color}
            d={[
              `M ${SWIMLANE_WIDTH * (index + 1)} 0`,
              "V 6",
              `A ${SWIMLANE_CURVE_RADIUS} ${SWIMLANE_CURVE_RADIUS} 0 0 1 ${
                SWIMLANE_WIDTH * (index + 1) - SWIMLANE_CURVE_RADIUS
              } ${SWIMLANE_HEIGHT / 2}`,
              `H ${SWIMLANE_WIDTH * (outputSwimlaneIndex + 1) + SWIMLANE_CURVE_RADIUS}`,
              `A ${SWIMLANE_CURVE_RADIUS} ${SWIMLANE_CURVE_RADIUS} 0 0 0 ${
                SWIMLANE_WIDTH * (outputSwimlaneIndex + 1)
              } ${SWIMLANE_HEIGHT / 2 + SWIMLANE_CURVE_RADIUS}`,
              `V ${SWIMLANE_HEIGHT}`,
            ].join(" ")}
          />,
        );
      }
      outputSwimlaneIndex += 1;
    }
  }

  // Add remaining parent(s), drawing -\.
  for (let index = 1; index < historyItem.parent_ids.length; index += 1) {
    let parentOutputIndex = -1;
    for (let lane = outputSwimlanes.length - 1; lane >= 0; lane -= 1) {
      if (outputSwimlanes[lane]!.id === historyItem.parent_ids[index]) {
        parentOutputIndex = lane;
        break;
      }
    }
    if (parentOutputIndex === -1) continue;
    paths.push(
      <GraphPath
        key={`parent-${index}`}
        color={outputSwimlanes[parentOutputIndex]!.color}
        d={[
          `M ${SWIMLANE_WIDTH * parentOutputIndex} ${SWIMLANE_HEIGHT / 2}`,
          `A ${SWIMLANE_WIDTH} ${SWIMLANE_WIDTH} 0 0 1 ${SWIMLANE_WIDTH * (parentOutputIndex + 1)} ${SWIMLANE_HEIGHT}`,
          `M ${SWIMLANE_WIDTH * parentOutputIndex} ${SWIMLANE_HEIGHT / 2}`,
          `H ${SWIMLANE_WIDTH * (circleIndex + 1)}`,
        ].join(" ")}
      />,
    );
  }

  // Draw | to *.
  if (inputIndex !== -1) {
    paths.push(
      <GraphPath
        key="to-node"
        color={inputSwimlanes[inputIndex]!.color}
        d={`M ${SWIMLANE_WIDTH * (circleIndex + 1)} 0 V ${SWIMLANE_HEIGHT / 2}`}
      />,
    );
  }
  // Draw | from *.
  if (historyItem.parent_ids.length > 0) {
    paths.push(
      <GraphPath
        key="from-node"
        color={circleColor}
        d={`M ${SWIMLANE_WIDTH * (circleIndex + 1)} ${SWIMLANE_HEIGHT / 2} V ${SWIMLANE_HEIGHT}`}
      />,
    );
  }

  const cx = SWIMLANE_WIDTH * (circleIndex + 1);
  const cy = SWIMLANE_WIDTH;
  const width =
    SWIMLANE_WIDTH * (Math.max(inputSwimlanes.length, outputSwimlanes.length, 1) + 1);

  let node: ReactNode;
  if (viewModel.kind === "HEAD") {
    node = (
      <>
        <circle
          cx={cx}
          cy={cy}
          r={CIRCLE_RADIUS + 3}
          fill={graphColor(circleColor)}
          stroke="var(--sidebar)"
          strokeWidth={CIRCLE_STROKE_WIDTH}
        />
        <circle
          cx={cx}
          cy={cy}
          r={CIRCLE_STROKE_WIDTH}
          fill="var(--sidebar)"
          stroke="var(--sidebar)"
          strokeWidth={CIRCLE_RADIUS}
        />
      </>
    );
  } else if (historyItem.parent_ids.length > 1) {
    node = (
      <>
        <circle
          cx={cx}
          cy={cy}
          r={CIRCLE_RADIUS + 2}
          fill={graphColor(circleColor)}
          stroke="var(--sidebar)"
          strokeWidth={CIRCLE_STROKE_WIDTH}
        />
        <circle
          cx={cx}
          cy={cy}
          r={CIRCLE_RADIUS - 1}
          fill={graphColor(circleColor)}
          stroke="var(--sidebar)"
          strokeWidth={CIRCLE_STROKE_WIDTH}
        />
      </>
    );
  } else {
    node = (
      <circle
        cx={cx}
        cy={cy}
        r={CIRCLE_RADIUS + 1}
        fill={graphColor(circleColor)}
        stroke="var(--sidebar)"
        strokeWidth={CIRCLE_STROKE_WIDTH}
      />
    );
  }

  return (
    <svg
      data-testid="acp-git-history-graph"
      aria-hidden="true"
      className="shrink-0 overflow-visible"
      width={width}
      height={SWIMLANE_HEIGHT}
      viewBox={`0 0 ${width} ${SWIMLANE_HEIGHT}`}
    >
      {paths}
      {node}
    </svg>
  );
}
