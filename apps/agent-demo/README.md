# Agent Demo

用于交互式概念演示的 React + TypeScript 组件库。用普通 TSX 编写场景，D3.js 绘制数据曲线与坐标轴，Anime.js 驱动数值状态的过渡。图表、说明和自定义 SVG 可以共享同一份 React 状态。

## 运行

```bash
cd apps/agent-demo
npm ci
npm run dev
```

默认打开「波的干涉」示例。它把可调波形、相量图和三段演示步骤连接在一起。示例源码在 `src/examples/wave-interference.tsx`。

## 编写一个演示

在子项目内从 `src/index.ts` 导入组件。在其他 React 项目里，通过构建好的包入口和 `@autonomics/agent-demo/styles.css` 引入组件及样式。

```tsx
import {
  Demo, Panel, Plot, Slider, StepControls, useDemo,
} from "@autonomics/agent-demo";
import "@autonomics/agent-demo/styles.css";

export function Parabola() {
  const demo = useDemo({ a: 1 }, [
    { title: "向上开口", values: { a: 1 } },
    { title: "向下开口", values: { a: -1 } },
  ]);
  const { a } = demo.values;

  return (
    <Demo title="抛物线" description="拖动滑块改变二次项系数。">
      <Panel title="函数曲线">
        <Plot label="抛物线" xDomain={[-3, 3]} yDomain={[-9, 9]}
          series={[{ label: "y = ax²", sample: x => a * x ** 2 }]} />
      </Panel>
      <Slider label="系数 a" value={a} min={-2} max={2} step={0.1}
        onChange={value => demo.setValues({ a: value })} />
      <StepControls demo={demo} labels={{ steps: "演示步骤", play: "播放", pause: "暂停", reset: "重置" }} />
    </Demo>
  );
}
```

| API | 用途 |
| --- | --- |
| `Demo`、`Panel` | 用 JSX 组合标题、说明、图形、控件和自定义组件 |
| `Plot` | 在二维坐标系里绘制多条曲线，每条曲线接收采样函数或 `[x, y]` 数据 |
| `Stage`、`Arrow`、`ShapePath` | 使用 SVG 坐标绘制向量、连线和闭合多边形，可混用原生 SVG |
| `Slider`、`Readout` | 绑定参数与读数 |
| `useDemo` | 管理数值状态、步骤预设、播放和暂停。可通过 `animateTo` 直接过渡到一组目标值 |
| `useDemoInteraction` | 向宿主公开当前状态、可测量结果和具名动作 |
| `StepControls` | 根据步骤预设显示可点击的章节和播放控件 |

步骤以初始值为基准覆盖 `values`。未指定的参数回到初始值。可通过 `duration`、`hold` 和 `ease` 调整过渡时长、停留时间和缓动。手动调节滑块会暂停播放并退出当前步骤。浏览器启用减少动态效果时，状态直接切到目标值。

## 构建产物

```bash
npm run build
npm test
```

- `dist/index.html` 是可离线打开的单文件示例，打包了 React、图表、动画与样式。
- `dist/sdk/` 提供组件库的 ES 模块、样式和 TypeScript 声明。将本地包作为依赖使用前先构建它。

## 在 Autonomics Wiki 中使用

在词条的「附件」里创建演示，或由有写权限的 Agent 调用 `wiki_attach_demo`。传入词条、`.tsx` 文件名和源码。源码使用单个默认导出 React 组件的 TSX 模块，可导入 `@autonomics/agent-demo`、`react`、`d3` 和 `animejs`。数据和子组件放在同一文件中。

将工具返回的 `wiki-demo` 围栏放进词条或聊天回复。查看器提供运行、停止、重启和全屏。使用 `useDemo` 定义步骤时，查看器还会提供播放、暂停、跳步和重置。源码窗口支持预览草稿、另存修订、复制引用和导出离线 HTML。

保存修订会生成新的附件引用。将它替换到需要更新的词条正文，历史版本仍可打开原演示。可以在附件列表摘除未被正文或保留版本引用的演示。

### 从 Agent 读取和操作演示

在演示的根组件调用一次 `useDemoInteraction({ state, observations, description }, actions)`。
`state` 和 `observations` 使用可序列化的 JSON 值。每个动作包含
`description` 和同步的 `run(input)`，由编写者校验输入后更新画面使用的状态。

调用 `wiki_preview_demo` 查看返回的 `interaction`。波干涉示例公开了相位差、
第二束振幅和合成振幅，并提供三个动作。依序传入以下动作可验证反相抵消：

```json
{
  "actions": [
    { "name": "setPhase", "input": 180 },
    { "name": "setAmplitude", "input": 1 }
  ]
}
```

每次预览从一个新实例开始，并在动作结束后返回状态和截图。使用 `delay_ms`
可以等待动画演进。动作只影响当前预览实例。
