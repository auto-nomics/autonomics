# 模型策略组

在模型目录之上增加**可命名的策略组**：用户把多个模型编成一组，选择「顺序主备」或
「加权分流」，然后把组设为全局默认或分配给某个 Agent。凡是接受单模型选择的地方
都接受组。

## 概念

| 名称 | 位置 | 含义 |
|---|---|---|
| 选择字符串（selection） | `runtime::model_bootstrap::parse_selection` | `provider:model` 或 `group:<id>`。provider 名不能含冒号，所以两者不会冲突 |
| 组 / 成员 | `model_groups` / `model_group_members` 表 | 组有稳定 ID、可改的名称；成员按列表顺序存储，由 provider 与模型名共同标识 |
| `ModelBinding` | `runtime::model_actor` | 选择字符串解析后的结果：一个具体 `Model`，或一个路由器加占位模型 |
| `ModelRouter` | `agentik_core::model_router` | 路由契约。策略在 agent 循环里，机制在路由器里 |
| `PoolRouter` | `runtime::model_pool` | 运行时的路由器实现：过滤 → 按策略选择 → 共享冷却 |

数据库升级后默认拥有零个组，旧的全局模型与 Agent 单模型选择不受影响。

## 路由策略（agent 循环）

- **每轮选一次**。`begin_turn` 清除当前成员，本轮第一次请求向路由器要一个成员。
- **轮内沿用**。后续请求（工具调用之后的推理）直接复用该成员，不再询问路由器，
  所以一轮只选择一次。
- **发送前复查资格**。每次请求前按成员检查工具调用、视觉能力与上下文预算；新的
  输入提高了要求（来了图片、上下文超窗）而当前成员不满足时，才重新选择。
- **故障切换共用 `max_retries` 预算**。可恢复的网络错误、超时、限流和服务端故障
  先向路由器报告失败，再从本次尚未尝试的合格成员中选下一个；每次上游尝试（不论
  成员）都消耗预算。全部成员都在冷却时等待最早可重试时间后再来一轮；预算用尽则
  返回带组名与已用尝试次数的错误。
- **发布即截止**。本次推理一旦向下游发布了文本、推理内容或工具调用片段，之后的
  断流直接结束请求（`StreamInterrupted`），不重试也不切换——否则观察方会看到拼接
  的两个答案。发布之前的断流等同于一次失败请求，照常切换。
- 参数错误（4xx 中不可恢复的那部分）直接上报，不进入路由。

`PoolRouter` 采用「过滤后选择」：先排除本次推理已尝试的成员、不满足能力的成员和
冷却中的成员，再在剩余成员上应用策略。顺序主备取第一个；加权分流按相对权重抽样
（3:1 表示两者都可用时约四分之三的新轮次选前者）。冷却以 `(provider, model)` 为键
在整个进程内共享，默认 30 秒。

每次选择都重新读取组快照，所以组的修改从下一轮生效。

## 存储

```sql
model_groups        (id TEXT PRIMARY KEY, name TEXT UNIQUE, strategy, created_at, updated_at)
model_group_members (group_id, position, provider_name, model_name, weight)
```

保存时校验：名称非空且唯一、至少一个成员、成员不重复、权重为正、每个成员都能按
当前目录解析。组被引用时不能删除——全局默认（`settings.active_model`）或任一
Agent 的 `preferred_model` 指向它时返回 409，并在消息里列出引用位置。

## HTTP 接口

| 方法 | 路径 | 说明 |
|---|---|---|
| `GET` | `/api/v1/model-config` | 目录响应增加 `groups`；`active_model` 可能是 `group:<id>` |
| `POST` | `/api/v1/model-config/groups` | 创建组，返回 201 |
| `PUT` | `/api/v1/model-config/groups/{id}` | 替换名称、策略与成员（ID 不变） |
| `DELETE` | `/api/v1/model-config/groups/{id}` | 删除；仍被选用时 409 |
| `PUT` | `/api/v1/model-config/active-model` | `spec` 接受 `group:<id>` |
| `PUT` | `/api/v1/agents/{name}/model` | `spec` 接受 `group:<id>` |
| `GET` | `/api/v1/agents/{name}/model` | 增加 `group`（配置的组名）与 `switch_reason`；`model` 是本轮实际成员 |
| `POST` | `/api/v1/agents` | `model_spec` 接受 `group:<id>` |

组的成员带 `resolvable` 标志；目录刷新后消失的预设成员标为不可用并附原因，运行时
跳过它。

## 可观测性

Agent 循环每次改变成员时写入 `RouteInfo`（组、成员、原因、尝试次数、序号）。host
在处理下一条事件前比较序号，有变化就广播既有的 `agent_model_changed`（`spec` 为
新成员），前端据此重新读取 `GET /agents/{name}/model` 得到组名与切换原因。

## 相关代码

- 契约与循环：`crates/agentik-core/src/model_router.rs`、
  `crates/agentik-core/src/context/workflow.rs`（`request_with_retries`）
- 路由器与冷却：`crates/runtime/src/model_pool.rs`
- 存储、actor 与绑定：`crates/runtime/src/model_bootstrap.rs`、
  `crates/runtime/src/model_actor.rs`
- HTTP：`crates/gateway/src/server/model_config.rs`、`crates/gateway/src/server/agents.rs`
- GUI：`apps/gui/src/features/system/model-groups.tsx`、agent composer 与列表的模型选择器
