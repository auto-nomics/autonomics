# 用系统托管的 Skills 逐步退役内置 Harness

状态为设计提案。下文的包名、API 扩展、会话策略及切换条件均为建议，现有实现单独标出。

## 1. 迁移目标

用户在 Autonomics 选择外部 ACP harness 后，可以直接完成查证、整理知识、撰写手稿等工作。新任务不再需要先启动内置 Agentik 智能体，再由它调用 `acp_dispatch`。**退役的对象是内置智能体的执行循环和对它的强制依赖。** Gateway、研究数据、工具实现、权限与历史仍由 Autonomics 管理。

按用户任务切换默认入口。第一条路径选「在 Wiki 中找到一条结论，查文献库核对引用，给出证据和缺口」。它能同时验证技能发现、跨工具调用、引用质量和只读边界。第二条路径在此基础上增加「检索候选、导入文献、更新指定 Wiki 卡片」，验证写入与恢复。

```text
GUI / TUI / autonomics run
        │ 新建研究会话，携带工作区、任务和引用
        ▼
Gateway ── AcpManager ── ACP ──► 外部 harness（模型、对话循环、原生工具）
   │           │                         ▲           │
   │           └── 安装选定的 SKILL.md ──┘           │ MCP
   │                                                 ▼
   ├── 会话记录、事件、权限请求 ◄────────────── 会话授权的 MCP relay
   └── 研究服务 ◄──────────────────────────── Research MCP
       Wiki / 文献库 / 数据湖 / 手稿 / 领域资源
```

| 归属 | 负责的行为 |
| --- | --- |
| 系统 Skill | 何时使用、如何查证、工具调用顺序、结果格式、缺失证据与失败时的处理 |
| 外部 harness | 模型选择与登录、推理和上下文管理、原生文件与终端操作、原生子任务 |
| Autonomics | 工具 schema 和执行、数据一致性、凭据、授权、审批、工作区、会话绑定、事件和审计 |

一个 Skill 覆盖一个可验收的任务。不要为每个工具建一个包，也不要把完整系统提示、Agentik 的角色身份和生命周期指令复制给外部 harness。Wiki 中由用户维护的方法仍作为知识条目按需读取，不会自动变成可安装的系统指令。

## 2. 现有基础与迁移清单

以 [SharedInfra::agent_tools](../../crates/runtime/src/host/shared_infra.rs) 和 [AgentBuilder](../../crates/agentik-core/src/agent_builder.rs) 为内置能力基线，对照 [Research MCP](../../crates/gateway/src/server/mcp.rs) 实际的注册、动态工具和参数守卫。提示素材来自 [system_prompt/sections](../../crates/agentik-core/src/prompt/system_prompt/sections)。每次迁移保留「任务、所需操作、实现位置、验收用例、去向」清单，标明保留、交给外部、替代或明确下线。

| 任务与建议包名 | 当前能复用的能力 | 切换前要补齐的部分 |
| --- | --- | --- |
| 查证与引用 `autonomics-evidence` | Wiki 读取、`bib_*` 查询、`literature_search` | 明确区分本库、外部候选、缺失证据，验证 citekey |
| 导入与知识维护 `autonomics-curation` | `curate` 层文献导入、Wiki 编辑和版本历史 | 写前核对目标，写后读回。MCP 的手工导入没有浏览器抓页，导出仅内联，`literature_attach` 也未注册，分别补齐或注明限制 |
| 数据定位 `autonomics-data` | 数据湖位置列表、搜索、检查，已有工作区挂载 | 注册、同步、删除、远端执行分开授权。沿用已有远端服务与审批 |
| 手稿 `autonomics-manuscript` | [手稿工具](../../crates/runtime/src/manuscript_tools.rs)已有读、改、编译和修订检查 | 分批开放 MCP，按 ACP 会话归因，保留基础修订号检查，编译单独控制 |
| 专业资源查询，按工作流分包 | Open Targets、ChEMBL、RCSB、STRING、KEGG、GWAS Catalog、OpenGWAS 的 Rust 实现 | 优先开放查询，凭据、限流、缓存留在服务端。下载与落盘另行授权 |
| 网页、下载、文件与产物 | 会话型 `desktop_browser`、工作区、`wiki_attach_artifact` | 区分桌面浏览器与内置 `browser_*`，保留受管下载和存储边界。常规代码与终端交给外部，验证产物路径和来源 |
| 上下文、记忆、计划、委派 | [context_pack](../../crates/runtime/src/acp_tools/context_pack.rs)、Wiki 的 ACP 卡片、ACP 会话存档 | 将引用打包与挂卡从内置 dispatch 提取为普通服务。会话计划交给外部，跨会话记忆只按授权提供。需要跨 harness 协作时由 Gateway 限制子任务范围、深度、取消和预算 |

最后一行不能靠指令复现。先保留旧委派记录和未完成任务，逐项确认替代方式。新会话默认不开放全局 `acp_dispatch`、`spawn_agent`、任意历史读取或全局记忆。保留独立的模型服务给文本改写等仍需要它的功能。

## 3. 系统包和安装生命周期

### 包来源

建议将源码放在 `crates/acp/managed-skills/<id>/`，每包有标准 `SKILL.md` 和可选的 `references/`。同级目录的 `catalog.toml` 供系统读取，随二进制发布。首版只含文档和模板，离线可安装，不做远端市场或可执行安装脚本。构建时校验名称、引用文件、版本和内容摘要。示例清单如下。

```toml
[[skills]]
id = "autonomics-evidence"
version = "1.0.0"
required_tools = ["wiki_search", "wiki_get", "bib_resolve_citekeys", "bib_get_article"]
optional_tools = ["bib_search_library", "literature_search"]
```

对应的 Skill 片段如下。运行时参数以 MCP schema 为准。

```markdown
---
name: autonomics-evidence
description: 用户要求核实 Wiki 结论、查找本库证据或检查引用时使用。仅查证，返回证据和缺口。
---
1. 从指定条目或 wiki_search 结果取得准确标题，用 wiki_get 定位相关卡片。
2. 用 bib_resolve_citekeys 批量解析引用，用 bib_get_article 核对支持该结论的原文或摘要。
3. 分列结论、证据定位、支持程度与缺口。只有摘要时注明。无法解析的键不得补造。
4. 用户允许外部检索且 `literature_search` 可用时，单列候选。候选在导入前不作为库内引用。
5. 缺工具时报告缺失项。不要直接读取应用数据库、令牌文件或改写条目。
```

### 谁安装、安装在哪里

1. 在现有 [Skills 面板](../../apps/gui/src/features/acp/acp-skills-panel.tsx) 增加「Autonomics 托管」。选择工作区、harness 和技能，预览实际路径、可见范围、冲突与所需工具。用户在应用托管的工作区选择要启用的 harness，可在同一面板显式更新、回退或停用。普通项目、worktree 与全局目录继续使用已有的通用安装方式。
2. 首批目标为 `codex`、`claude-code`。按当前 [providers](../../crates/acp/src/skills/providers.rs) 和 [profiles](../../crates/acp/src/skills/profiles.rs)，工作区主副本在 `.agents/skills/<id>`，Claude Code 另放 `.claude/skills/<id>` 链接或副本。共用目录的其他 harness 也可能发现该包。安装预览必须展示这一点。禁止以「对某会话停用」暗示共享目录内的文件已经不可见。
3. 对支持动态根的 preset，可将版本目录作为 `SkillRoot::plugin` 传入 [launch](../../crates/acp/src/skills/launch.rs)，适合不希望改动仓库的用户。当前动态加载表未覆盖 Codex 和 Claude Code。扩展时要验证 [manager](../../crates/acp/src/manager.rs) 实际写入参数、环境及 `plugin_dirs`，按每个根判断是否成功。不能安装时可提供显式的任务指令模式，标明「仅指令」，不计入原生安装成功。

### 版本、所有权和恢复

- 新增托管来源标识，用服务端内置目录解析 `id + version + digest`，复用 [install.rs](../../crates/acp/src/skills/install.rs) 的目录校验、暂存、原子替换、账本、恢复日志和扫描缓存失效。通用安装接口不能自行声明系统来源。已有用户包即使同名也不自动接管。
- 第一个 PR 在同一份安装账本中保存工作区、技能和 harness ID 集合。实际文件沿用 `destination_identity + name` 作为安装键。变更按选中 harness 的 preset 合并落点，预览后提交账本修订号，过时请求返回 409。文件和账本变更共用恢复日志。
- 版本以物理目录为单位。工作区有活跃会话时，先停止会话再变更。系统只替换归属明确且摘要匹配的文件。显式更新后可回退到上一个仍随应用发布的版本，回退成功后清除该恢复点。会话启动快照与 MCP 依赖检查在第二个 PR 实现。
- 预览显示实际路径、操作和冲突。移除某个 harness 后，仍有其他 harness 需要的路径会保留。最后一个绑定撤销时仅移除未修改的托管文件。修复缺失文件可重新预览并提交。通用卸载入口会引导用户在工作区停用系统技能。

## 4. 从安装到实际调用

### 研究会话的启动顺序

1. 用户在 Wiki 选「核对引用」。Gateway 按工作区默认 harness 创建普通 ACP 会话，追加可选字段 `research_task = "verify_citations"` 和目标引用。任务对应的 Skill 和允许操作由服务端解析。缺少外部 harness 时提供配置入口，过渡期可显式选择内置执行。普通 ACP 会话保持现有行为，`selection_only` 拒绝研究配置。
2. 在 `boot_live_session` 启动进程前检查绑定、版本和同名冲突。按 harness 的有效环境、实际工作目录和 preset 扫描，复用 [技能发现](../../crates/acp/src/skills/discovery.rs) 和 [命令方言](../../crates/acp/src/dialect.rs)。明确任务通过已验证的原生调用方式指定 Skill，或在任务提示中要求读取已核验的文件。普通会话让 harness 按描述自主选择。只传目标条目、卡片、引用和必要摘要，保持用户原始消息可回放，避免把业务数据写入持久指令。
3. 复用 [MCP delivery](../../crates/acp/src/mcp/delivery.rs) 发送会话授权。在 ACP 握手过滤后检查目标确为内置 `autonomics-research`，再按当前策略核对必需工具。仅设置 `attach_mcp` 或观察到 `mcp_attached` 不足以确认这一点，其他 MCP 也能令该值为真。目标被遮蔽、适配器忽略 MCP 或必需工具缺失时，暂停此任务并显示原因。可选工具缺失则明确缩小结果范围。
4. 通过现有事件流展示进度、权限请求与结果。恢复、fork、handoff 和新进程启动时，根据目标 harness 和当前权限重算可用性，不沿用旧授权结论。拒绝或失败后不偷偷切回内置执行，也不把原任务再次发送给其他模型。

面板分开展示以下事实，避免把预检当作执行证明。

| 状态 | 判定证据 |
| --- | --- |
| 已安装 | 账本归属、路径、摘要及该 provider 放置结果一致 |
| 预计可见 / 已报告 | 分别来自文件扫描与 harness 原始命令上报。合并后的命令列表不能用来证明原生加载 |
| 工具可用性 | 区分服务端预检通过、已投递、目标会话真实调用成功。未上报的状态保留未知 |
| 任务已验证 | 指定版本组合跑过固定样例，调用轨迹与结果断言通过。模型声称「已加载」不能单独作为依据 |

### 引用核验 API

Wiki 阅读视图的「核对引用」操作让用户选择托管工作区及已绑定证据技能的 harness。创建成功后打开新的 ACP 会话，并以当前 Wiki 条目 ID 提交核验任务。若 Gateway 拒绝创建，会在原弹窗内显示原因。

通过 `POST /api/v1/acp/sessions` 创建引用核验会话。工作区需要先为该 harness 启用 `autonomics-evidence`。

```json
{
  "research_task": "verify_citations",
  "workspace_id": "<managed workspace id>",
  "harness_id": "<enabled harness id>",
  "auto_start": true
}
```

请求成功后通过现有会话 prompt 接口提交待核验的条目、卡片或引用。创建时检查任务工具是否由 Gateway 提供，并检查实际 harness 绑定、已安装版本、共享文件摘要和对应 provider 路径。缺失或被修改的放置返回冲突。启动和恢复进程前重新检查文件。切换 harness 前检查目标绑定，已有会话的 MCP 限制在 fork 与 handoff 后继续生效。

启动阶段还会确认实际投递的 MCP 列表含内置 Research MCP。任务提示指向经过预检的 `SKILL.md`，会话响应中的 `research_task` 标记该任务。适配器的原生发现结果和模型执行质量由后续验收验证。

### 权限边界

[现有 relay](../../crates/gateway/src/server/mcp_relay.rs) 按会话解析 `mcp_access`，结合 Wiki、文献写开关。直接 `/mcp` 的配置与 ACP 会话模式分开处理。新增研究任务只在现有权限上收窄，安装、升级和切换 Skill 都不改变授权。

- 在 Gateway 维护任务允许的工具与操作，Skill 清单仅声明依赖。对受管任务，`initialize.instructions`、`tools/list`、`tools/call` 共用相同策略。每次调用重新检查授权和参数，包含动态注册的 `desktop_browser`。取消授权后立即拒绝新调用并撤销相应 grant，旧客户端即使缓存工具列表也不能继续调用。策略缺失时拒绝受管请求。
- **核对引用**默认仅允许上述四个必需读取工具和 `bib_search_library`。当前 `read_only` 仍含 `wiki_attach_artifact`，真实 ACP 会话还可能有桌面浏览器。两者均不属于本任务。外部检索在扩展任务中单独选择，`literature_search` 的默认来源含外部数据库，若仅允许本库则禁用该工具或由服务端强制 `sources=["local"]`。
- **整理知识**需已有 `curate` 授权和对应域写开关。按任务限定可写目标，排除永久清理、集合 `erase` 等操作。对导入和 Wiki 编辑分别记录请求标识、候选、返回 citekey、条目版本和结果。若导入成功后编辑冲突，保留已导入记录，重读目标后仅续做未完成步骤。写请求超时且结果未知时先核对实际状态。
- **边界说明。** 这些限制只约束 Autonomics 提供的服务。外部 harness 的 shell、原生联网、其他 MCP 和同用户文件访问需要其自身权限策略或进程隔离。要求严格本地运行的任务只允许在可验证隔离的环境执行。显示将传给外部模型的数据范围。Skill、日志和提示里不写网关管理令牌、服务密钥或授权头。

### 最小接口变更

沿用 [ACP 路由](../../crates/gateway/src/server/acp_mcp_skills.rs)、现有会话 API 和 `SkillsChanged` 事件。建议在 `/api/v1/acp` 下增加以下接口。

| 接口 | 用途 |
| --- | --- |
| `GET /skills/system` | 返回随应用发布的包、当前版本和工具依赖 |
| `GET /workspaces/{id}/system-skills` | 返回工作区的技能版本、恢复点、绑定和修订号 |
| `POST /skills/system/preview` | 按工作区、技能 ID、目标 harness ID 集合及操作预览落点、冲突和当前修订号。预览只读 |
| `PUT /workspaces/{id}/system-skills` | 提交预览所用的操作和修订号。空集合表示停用，回退保留现有 harness 集合 |
| `GET /sessions/{id}/system-skills` | 后续会话集成拟增加此接口，显示启动快照和工具可用性 |

首版从工作区记录推导路径，从随应用发布的包解析内容。Gateway 提供 API，ACP crate 负责计划、落盘和账本。新增接口纳入 OpenAPI，Skills 面板提供操作入口。

## 5. 逐步切换与退役

| 阶段 | 交付与用户入口 | 进入下一阶段的条件 |
| --- | --- | --- |
| P0 基线 | 记录内置任务样例、数据变化、耗时和错误。固定测试库、Wiki 条目及缺失引用，建立任务清单 | 每项能力都有归属，能在隔离副本上比较结果，不对真实数据双写 |
| P1 只读试点 | Skills 面板启用 `autonomics-evidence`，Wiki 提供「核对引用」，先支持托管工作区的 Codex、Claude Code | 每种拟启用的适配器都独立通过真实加载、真实调用、引用正确性、拒绝越权与卸载测试。只给通过的组合开放入口 |
| P2 受控写入 | 加入文献导入、Wiki 更新和工作区产物。将上下文打包、挂卡和结果回写移出内置调度路径 | 可验证写入归因、版本冲突、部分成功恢复、取消和重启。新任务可按工作区选 ACP 为默认 |
| P3 扩展与替换 | 按使用频率补齐手稿、数据湖、专业资源、浏览器、下载和协作。GUI、TUI、headless 共用同一任务选择与会话路由 | 完成所需任务无需启动内置 agent。保留 CLI 的 JSONL、退出码、取消和结果文件契约，无法交互审批时明确失败 |
| P4 解耦与退役 | 默认关闭内置执行，保留历史读取与限时兼容开关。再删除已无调用方的执行路径 | 无内置模型配置、无 RuntimeHost 实例时，Gateway 能启动并完成研究任务。所有必保任务通过，旧记录可读，无在途旧任务 |

**关键工程依赖。** [daemon.rs](../../crates/gateway/src/daemon.rs) 当前先启动 `RuntimeHost`，再从 `host.infra()` 取得 MCP、Wiki 和数据湖依赖。[实例锁](../../crates/runtime/src/host.rs) 也在 Host 中。P1 可保留这条启动链，P2 起并行拆分。先把单写者锁和研究服务初始化提升到 daemon，令 MCP、工作区、Wiki 和历史读取共享同一组句柄，再将内置 `HostControl`、driver、模型路由和 agent 激活改为可选。处理 `/state`、历史和旧命令路由的无 Host 状态。可继续复用 `ToolRegistration`、工具宏和存储类型，删除执行循环无需先重写所有工具。

**切换方式。** 新建任务按用户本次选择、工作区任务默认值、应用默认值的顺序决定执行端。一旦创建就绑定到具体会话。过渡期默认值仍指向内置执行，已验证的任务可逐个切换。保留内置与 ACP 各自的会话存储和事件格式，只有需要统一展示的状态与 headless 的 [RunEvent 转换](../../crates/headless/src/gateway_runner.rs) 在边界适配。现有模型策略组不能直接映射为外部模型 ID，外部会话按 harness 提供的选项独立配置。

**已有数据。** 旧 agent 保留原 ID、转写、计划、委派状态和 Wiki 的 `agent` 卡片。用户选择「在 ACP 中继续」时，预览并发送有界交接摘要、已完成操作、待办、引用和产物，创建带来源链接的新 ACP 会话。保留原卡片，另行关联 `acp` 卡片。不要将旧上下文伪装成供应商原生会话，也不自动外发全部记忆。

**回退。** 按任务和工作区保存默认执行方式，切换只影响新任务。兼容期内可以独立回退入口、Skill 版本或适配器版本。已开始的写任务必须先确认状态，再决定续做。回退软件不会撤销已提交的文献或 Wiki 修改。最终移除内置路径前，验证没有可用 harness 时仍可浏览、编辑、导出和配置服务。

## 6. 第一批 PR 和验收

1. **系统包与账本。** 提交一个真实的证据核验包、清单校验、托管来源、预览与工作区绑定。扩展 [acp_mcp_skills.rs](../../crates/gateway/tests/acp_mcp_skills.rs)，覆盖双 provider、重复安装、同名用户包、修改保护、部分放置、并发、重启恢复和最后一个引用卸载。
2. **会话与工具策略。** 引入核验任务，增加 MCP 投递诊断和逐调用守卫。测试无 MCP、仅有第三方 MCP、权限撤销、伪造调用、恢复、fork、handoff、选择改写隔离。先用假适配器断言协议和错误路径。
3. **用户闭环。** 增加面板和 Wiki 操作，使用 Playwright 验证预览、启用、运行、失败提示与停用。用隔离工作区和真实适配器执行固定用例，记录适配器、CLI、模型、Skill 版本以及成功率、耗时和人工干预次数。

首个验收用例在测试 Wiki 卡片中布置一个有效引用和一个缺失引用，另在库中放一篇标题相似但结论不符的文章。要求输出准确定位原卡片和支持证据，标出缺失键，不以相似标题代替证据。检查 relay 调用、模拟检索服务的请求计数与测试库前后快照，确认没有导入、编辑、附加产物或通过研究服务进行外部检索。再禁用 Research MCP 并重复，期望得到可操作的缺失提示，且没有转交内置 agent。只有这一闭环通过，才切换相应任务的默认入口。

### 真实 ACP 验收

使用已登录的 ACP 适配器、Node.js 24 与 Playwright Chromium。先在 `apps/gui` 安装依赖并运行 `npm run build:gateway`，再从仓库根目录执行验收。默认使用本机 `codex-acp`。

```bash
cargo test --locked -p gateway --test acp_citation_verification_live -- --ignored --nocapture
AUTONOMICS_LIVE_ACP_COMMAND=claude-agent-acp AUTONOMICS_LIVE_ACP_PRESET=claude-code \
  cargo test --locked -p gateway --test acp_citation_verification_live -- --ignored --nocapture
```

测试在临时目录创建研究服务与合成条目，使用真实浏览器操作 Wiki 工具栏。它要求适配器完成 Wiki 读取、引用解析和文献读取，随后准确报告摘要结果及无法解析的引用。测试对比前后的条目、卡片、附件和文献库。外部模型会收到合成证据和核验请求。若需保留界面，给 `AUTONOMICS_WIKI_LIVE_SCREENSHOT` 指定测试环境外的图片路径。

2026-12-19 在隔离 Gateway 上各执行一次。两次均读取了工作区安装的证据技能、核对了有效和缺失引用，报告了摘要中的 68%，且没有修改研究数据。未出现需要人工批准的请求。

| ACP 适配器 | 会话显示的模型 | Skill 版本 | 验收总耗时 |
| --- | --- | --- | --- |
| Codex ACP 2.16.1 | `gpt-6.2-sol[low]` | 1.1.0 | 39 秒 |
| Claude Code ACP 0.115.1 | `glm-5.4 (sonnet)`（本机配置） | 1.1.0 | 71 秒 |
