# Codex 多 Agent 通信移植准备

Codex 参考基线为本地 checkout `/mnt/disk3/codex` 的 `2110f857a8`。建议先实现 V2 的邮箱与等待语义，再根据实际使用需求决定是否启用 V3 的唤醒与结果回报策略。两种版本共用消息路由和轮次接入。

## 行为对照

| 操作 | Codex V2 | Codex V3 | Autonomics 接入点 |
| --- | --- | --- | --- |
| `send_message(target, message)` | 仅入箱。空闲目标保持空闲，活跃目标在输入边界消费 | 发送给 worker 可触发轮次，发送给根 Agent 仅入箱 | 在 runtime 增加独立投递命令，使用 `AgentPath` 和 `MessageOrigin::Agent` |
| `followup_task(target, message)` | 投递任务并允许启动轮次 | 同 V2 | 复用身份解析、dormant activation 与 relay，保持单会话串行执行 |
| `wait_agent(timeout_ms)` | 等调用者自己的邮箱活动或用户输入，也可超时；无需目标列表 | 同 V2 | 在 agentik-core 接入当前轮次的输入活动订阅 |
| `interrupt_agent` | 中断目标当前轮次 | 同 V2 | 已有子 Agent 中断命令和取消传播 |
| 任务结果 | 父 Agent 接收不触发轮次的完成通知 | 成功结果由 worker 主动报告，异常仍走完成通知逻辑 | 按新任务的轮次关联生成通知，旧委派仍由 delegation ledger 返回结果 |

Codex 实现入口位于 `core/src/tools/handlers/multi_agents_v2/`，投递模式与完成通知见 `core/src/agent/control/{delivery,completion}.rs`，邮箱见同目录 `mailbox.rs`，轮次输入见 `core/src/session/turn_input.rs`。默认等待 30 秒，下限 10 秒，上限 1 小时。低于下限时钳制并报告，高于上限时返回错误。

## 移植切片

1. **路由与邮箱。** 在 `crates/runtime/src/control.rs` 和 `crates/runtime/src/host/commands/` 增加具备明确投递模式的命令。Host 从工具注册绑定取得调用者身份，从 registry 解析目标，给消息保留稳定 ID、发件人与收件人、正文、种类和可选轮次关联。首版建议允许父子双向消息，启动任务与中断继续限于直接子 Agent。兄弟、跨分支和完整的 Codex 路径引用规则单独评估。接受回执应表示消息已经入箱。仅入箱的消息随 Agent 身份保留，实例被回收或尚未激活时仍可在下次输入边界被消费；进程重启后的交付保证另外定义。
2. **输入边界与等待。** 在 `crates/agentik-core/src/agent.rs` 和 `crates/agentik-core/src/context/workflow.rs` 接入邮箱。现有 `MessageInject` 可以驱动轮次，活跃轮次里的处理还可以设置 `turn.delegation_id`，因此需要显式区分普通消息与任务，并在安全的模型调用边界消费。使用能同时观察当前未读状态和后续变化的订阅，处理等待前已入箱、订阅期间到达和中断取消。等待工具只报告唤醒原因，模型内容从输入边界注入一次。保留原有 `wait_task` 与 `view_task_results` 的行为。
3. **工具与结果。** 在 `crates/runtime/src/host_tools/` 注册新工具，先按新任务的轮次关联接入完成通知。终止事件与用户插话可能交错，应按引发任务的消息和实际执行轮次关联，避免回错结果。保留现有 `delegate_to` 及其持久化 ledger，防止同一旧委派同时产生工具结果与邮箱通知。随后评估 V3 worker 唤醒、主动报告以及工具描述与提示词。

## 验收

- 仅入箱消息可以发给工作中、空闲和 dormant 的收件者，并在下一次允许的输入边界按入箱顺序注入一次。空闲或 dormant 收件者在 V2 中不会因此启动轮次。
- Follow-up 可以唤醒 dormant 子 Agent。并发 follow-up 和用户输入保持轮次关联，启动失败可观察，中断后同一身份可继续接收 follow-up。
- 等待覆盖已有未读消息、订阅后到达、用户输入、超时和取消，尤其验证等待工具运行时输入队列仍能发出唤醒信号。
- 拒绝未知或越权目标，校验空白正文。完成、失败和中断不会重复通知，旧委派任务仍能通过原工具读取结果。
- 实现后从仓库根目录运行 `cargo fmt --all --check`、`cargo test --locked -p runtime -p agentik-core` 和 `cargo clippy --workspace --locked -- -D warnings`。
