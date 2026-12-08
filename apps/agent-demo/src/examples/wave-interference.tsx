import {
  Arrow, Demo, Panel, Plot, Readout, Slider, Stage, StepControls, useDemo, useDemoInteraction,
  type DemoStep, type Point,
} from "../index";

type WaveState = { phase: number; amplitude: number };
const presets: readonly DemoStep<WaveState>[] = [
  { title: "同相增强", values: { phase: 0, amplitude: 0.75 },
    description: "相位相同时，两个波峰同时到达，合成振幅等于两束振幅之和。" },
  { title: "错开四分之一周期", values: { phase: 90, amplitude: 1 },
    description: "两支相量互相垂直。合成振幅等于直角三角形斜边的长度。" },
  { title: "反相抵消", values: { phase: 180, amplitude: 1 },
    description: "振幅相同且相位相反时，每个位置的位移相加都等于零。" },
];
const radians = (degrees: number) => degrees * Math.PI / 180;
const xDomain: Point = [0, 360];
const yDomain: Point = [-2.6, 2.6];

function Phasors({ phase, amplitude }: WaveState) {
  const x = 162;
  const y = 100;
  const scale = 54;
  const first = x + scale;
  const totalX = first + scale * amplitude * Math.cos(radians(phase));
  const totalY = y - scale * amplitude * Math.sin(radians(phase));
  const totalExists = Math.hypot(totalX - x, totalY - y) > 2;

  return (
    <Stage width={380} height={214} label="第一束与第二束波的相量首尾相接，合成相量从起点指向终点">
      <path d={`M28 ${y}H344 M${x} 16V190`} fill="none" stroke="var(--ad-line)" />
      <text x="344" y={y + 20} textAnchor="end" className="ad-axis-label">实轴</text>
      <text x={x - 9} y="24" textAnchor="end" className="ad-axis-label">虚轴</text>
      <circle cx={first} cy={y} r={amplitude * scale} fill="none" stroke="var(--ad-line)" strokeDasharray="3 5" />
      <Arrow x1={x} y1={y} x2={first} y2={y} stroke="var(--ad-cyan)" />
      {amplitude > 0.02 && <Arrow x1={first} y1={y} x2={totalX} y2={totalY} stroke="var(--ad-mint)" />}
      {totalExists && <Arrow x1={x} y1={y} x2={totalX} y2={totalY} stroke="var(--ad-amber)" strokeDasharray="4 4" />}
      <circle cx={x} cy={y} r={3} fill="var(--ad-ink)" />
      <circle cx={totalX} cy={totalY} r={4} fill="var(--ad-amber)" />
    </Stage>
  );
}

export function WaveInterference() {
  const demo = useDemo<WaveState>({ phase: 0, amplitude: 0.75 }, presets);
  const { phase, amplitude } = demo.values;
  const first = (x: number) => Math.sin(radians(x));
  const second = (x: number) => amplitude * Math.sin(radians(x + phase));
  const total = Math.hypot(1 + amplitude * Math.cos(radians(phase)), amplitude * Math.sin(radians(phase)));

  useDemoInteraction({
    state: { phaseDegrees: phase, secondAmplitude: amplitude, step: demo.step, playing: demo.playing },
    observations: { resultantAmplitude: total },
    description: `相位差 ${phase.toFixed(1)}°，合成振幅 ${total.toFixed(2)}。`,
  }, {
    setPhase: {
      description: "Set the phase difference in degrees. Input: number from 0 to 360.",
      run(input) {
        if (typeof input !== "number" || !Number.isFinite(input) || input < 0 || input > 360) {
          throw new Error("Phase must be a number from 0 to 360 degrees.");
        }
        demo.setValues({ phase: input });
      },
    },
    setAmplitude: {
      description: "Set the amplitude of the second wave. Input: number from 0 to 1.5.",
      run(input) {
        if (typeof input !== "number" || !Number.isFinite(input) || input < 0 || input > 1.5) {
          throw new Error("Amplitude must be a number from 0 to 1.5.");
        }
        demo.setValues({ amplitude: input });
      },
    },
    reset: { description: "Restore the initial wave settings.", run: demo.reset },
  });

  return (
    <Demo title="波的干涉" description="调整两列同频波的相位差和振幅，观察叠加后的波形。">
      <div className="wave-grid">
        <Panel title="两列波与合成波">
          <Plot label="第一束、第二束与合成波的位移曲线" xDomain={xDomain} yDomain={yDomain}
            xLabel="位置相位 (°)" yLabel="位移" height={298} series={[
              { label: "第一束", sample: first, dashed: true },
              { label: "第二束", sample: second, dashed: true },
              { label: "合成波", sample: x => first(x) + second(x) },
            ]} />
        </Panel>
        <Panel title="相量相加" className="wave-phasors">
          <Phasors phase={phase} amplitude={amplitude} />
          <Readout label="合成振幅">{total.toFixed(2)}</Readout>
        </Panel>
      </div>
      <Panel className="wave-controls">
        <Slider label="相位差" value={phase} min={0} max={360} step={1}
          format={value => `${Math.round(value)}°`} onChange={value => demo.setValues({ phase: value })} />
        <Slider label="第二束振幅" value={amplitude} min={0} max={1.5} step={0.01}
          format={value => value.toFixed(2)} onChange={value => demo.setValues({ amplitude: value })} />
      </Panel>
      <StepControls demo={demo} labels={{ steps: "干涉情形", play: "播放", pause: "暂停", reset: "重置" }} />
    </Demo>
  );
}
