# Orca 远程主机实现与 Autonomics 移植方案

建议每个 SSH 目标只由一个对象决定何时连接、重试和断开。连接中断时，客户端把执行结果标为待确认，重连后向远端查询。远端服务负责工作区、进程和历史。Autonomics 可让已有 gateway 承担这些职责，沿用 REST 与 SSE。

源码基线为 Orca `88fb53d` 和 Autonomics `fb2db0d8c`。实验使用隔离的 OpenSSH 和模拟服务。 [上游提交](https://github.com/stablyai/orca/commit/88fb53d14b4cb77160f08faf75b64e0c92aae360)

## Orca 如何管理 SSH 主机

| 环节 | 实现与移植要点 |
| --- | --- |
| 登记 | Electron IPC 负责目标增删改查，SSH registry 管理目标记录。独立的路由解析模块用 `ssh -G` 计算有效地址和代理配置。显示名称、SSH 路由和运行时标识承担不同职责。 [CRUD](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ipc/ssh/ssh-target-crud-handlers.ts) · [路由解析](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ssh/targets/ssh-target-route-resolution.ts) |
| 连接 | `connectTarget` 在目标粒度合并并发连接请求，用 authority 判断异步结果是否仍有效。自动连接尊重用户断开状态。传输支持系统 OpenSSH 和 `ssh2`，选择受目标配置与认证能力影响。 [连接流程](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ipc/ssh/ssh-connect-flow.ts) · [传输选择入口](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ssh/connection/ssh-connection-attempt.ts) |
| 启动与更新 | 已登记的 managed environment 先确保隧道与运行时可服务，再检查更新。空主机可部署 `orcad`。旧 relay 主机走转换流程，活跃或无法确认已退出的终端会影响转换决策，另有兼容桥接。部署按目标平台选制品，上传到版本目录，再持锁激活。运行时不可用有独立原因，更新失败可独立显示。 [连接决策](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ssh/host-server/ssh-host-server-on-connect.ts) · [制品部署](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/managed-server/install/orcad-remote-deploy.ts) · [更新状态](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ssh/host-server/managed-server-update-check.ts) |
| 控制 | 客户端通过 SSH 隧道连接远端运行时，隧道实现可以回退到 SSH stdio bridge。应用操作进入远端 runtime RPC，例如 `worktree.list` 和 `terminal.subscribe`。终端订阅从已有 PTY 读取并支持快照和流，重新连接时可以附着已有终端。 [隧道传输](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/managed-server/lifecycle/orcad-managed-tunnel-transport.ts) · [工作区目录](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/runtime/rpc/methods/workspaces/worktree-catalog-methods.ts) · [终端订阅](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/runtime/rpc/methods/terminal/terminal-subscribe-method.ts) |
| 恢复 | 主机连接状态、运行时就绪状态和端口转发分别跟踪。新传输建立后重建保存的转发。同一传输只重试失效的转发。 [转发恢复](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ipc/ssh/ssh-managed-port-forward-restore.ts) · [SSH 使用文档](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/docs/site/content/docs/ssh.mdx) |

Orca 也支持用户自行运行 `orca serve`，由客户端配对访问。两种模式都可以共用“已验证的运行时”接口，SSH 模式额外管理底层连接。 [Remote Orca Servers](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/docs/site/content/docs/remote-servers.mdx)

## 在 Orca 内保留现有功能，简化连接流程

一次连接的进度分散在 IPC 的 `connectInFlight`、SSH 管理器的 `connectingTargets` 和隧道管理器的 `inFlight`。断开另有按目标串行的队列。它们各自保护的资源不同。比如两个环境共用一条 SSH 连接时，替换其中一个隧道应保留另一个。 [IPC 请求](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ipc/ssh/ssh-connect-flow.ts#L92) · [SSH 连接](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ssh/connection/ssh-connection-manager.ts#L20) · [环境隧道](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/managed-server/lifecycle/orcad-managed-tunnel-manager.ts#L47) · [清理队列](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ipc/ssh/ssh-target-lifecycle-queue.ts)

1. **按目标统一决策。** 每个 `targetId` 由一个 `HostSession` 处理连接意图、并发合并、重试和对外状态。内部按 `environmentId` 管理隧道及配对。IPC、唤醒、自动重连都投递给同一入口，底层传输报告结果。用现有注册代次和连接代次判断结果归属，保留配对校验及独立断开某个环境的能力。 [代次与取消](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ssh/connection/authority/ssh-provider-authority.ts) · [手动断开](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ipc/ssh/ssh-host-user-disconnect.ts)
2. **集中发布连接结果。** `doConnect` 的 managed 和 bridged 分支都要等待旧终端桥接，再检查是否已断开。两处分支共用一次“等待桥接、核对归属、发布结果”的操作。异步任务只交回候选资源。当前代次接管并发布，过期任务只清理自己仍持有的资源。后台迁移失败时继续用原桥接服务已有终端。安装、切换等有副作用的步骤仍在执行前检查所有权。 [分支与资源移交](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ipc/ssh/ssh-connect-flow.ts#L176)
3. **让常规重连只做必要工作。** 已配对、协议兼容且可服务的主机，校验身份和就绪后即可使用。首次可用后再检查可选更新。首次部署、未完成的迁移、没有活动版本和必须升级的情况仍由准备流程处理。升级切换保留远端互斥锁，在锁内复核运行中的终端和版本。多台桌面连接同一主机时，本机队列只能约束本机。 [连接决策](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ssh/host-server/ssh-host-server-on-connect.ts#L120) · [激活锁](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/managed-server/install/orcad-remote-deploy.ts#L136)
4. **统一判断能否启动新任务。** 上游允许 `connected` 携带 `serving: unverifiable`，也允许旧桥接继续服务已有终端。由主进程根据当前连接、配对、服务状态和操作能力统一给出可执行的动作及原因。UI 和 CLI 共用这一判断，执行前由服务端复核。 [状态发布](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ipc/ssh/ssh-host-server-connect.ts#L74) · [服务状态](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/ssh/host-server/managed-server-serving-gate.ts) · [隧道身份](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/src/main/managed-server/lifecycle/orcad-managed-tunnel-identity.ts)

先给桥接后的状态发布补上并发测试，再统一重试和状态发布。

- 旧连接等待桥接时用户断开并重连，旧回调返回后新连接仍可用。
- 同一目标下移除一个环境，另一个环境的请求和转发继续工作。
- 兼容版本的更新检查超时，用户仍能打开工作区。此时若启动终端，更新任务应在切换前重新检查并推迟激活。

重构前后用同一主机对比从点击连接到首个工作区请求成功的时间、每次重连的 SSH 握手次数及断开后的残留转发数。

## Autonomics 首期方案

建议先让 Linux 控制端连接已运行兼容版 gateway 的 Linux 主机。用户在同一工作台可打开多台主机的工作区。浏览器和 Electron 只访问控制端 gateway。首期交付主机登记、连接、断开、远端工作区选择、ACP 对话、权限应答、取消和重连。

### 工作区和会话都带来源

- **主机登记。** 远端在状态目录生成并持久化 `runtime_id`，每次进程启动生成 `boot_id`。建议远端 `autonomics serve status` 显示运行时 ID 和套接字绝对路径。控制端保存已确认的 ID、SSH 别名与该路径。可按数据湖位置 ID 精确查找并预填别名，执行时使用登记的配置。位置探测会更新 `updated_at`，用它判断路由变更会误断连接。 [位置字段](../../crates/data-lake/src/types.rs#L32) · [精确查找](../../crates/data-lake/src/storage.rs#L387) · [探测写入](../../crates/data-lake/src/storage.rs#L452)
- **直接引用远端资源。** 工作区用 `(runtime_id, workspace_id)` 标识，会话用 `(runtime_id, session_id)` 标识。一个运行时可以有多个工作区。控制端只保存指向远端工作区的引用。旧工作区的 `target_location_id`、`remote_root_path` 继续描述数据位置和挂载，只有显式选择远端工作区才改变执行位置。 [工作区字段](../../crates/acp/src/workspace/mod.rs#L197) · [挂载解析](../../crates/acp/src/workspace/mod.rs#L1288)
- **在入口确定执行端。** 控制端为允许的操作注册具体路由，例如 `POST /api/v1/hosts/{runtime_id}/acp/sessions`。控制端转给远端 `POST /api/v1/acp/sessions`，使用远端的 `workspace_id` 和 `harness_id`。远端 `AcpManager` 解析目录、启动 `AcpProcess` 并写入历史。远端离线时返回目标错误。GUI 的缓存、进行中的请求和标签页使用同一组复合键，本地系统文件操作只接受本地引用。 [会话创建](../../crates/acp/src/manager.rs#L705) · [进程启动](../../crates/acp/src/client.rs#L193) · [GUI 缓存](../../apps/gui/src/features/acp/acp-store.ts#L310) · [Electron 文件操作](../../apps/gui/electron/main.cjs#L210)

### 每个目标共用一条 SSH 连接

建议在远端 gateway 增加可选的 Unix 域套接字监听，复用现有 Axum 处理函数。控制端用系统 OpenSSH 的 `-L local_socket:remote_socket` 转发，两个 reqwest 客户端分别处理普通请求和长连接 SSE，共用这一条 SSH 连接。每次尝试在私有目录创建独立的短路径，省去本地 TCP 端口分配和远端端口变化后的重新发现。 [OpenSSH 转发](https://man.openbsd.org/ssh.1#L) · [reqwest 0.13.5](https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html#method.unix_socket) · [现有客户端](../../crates/gateway/src/client.rs#L102)

这种设计适用于两端各有独立用户账户、信任该账户下所有进程的场景。SSH 使用已验证的主机密钥和非交互认证。两端私有目录限制为 `0700`，远端核对连接方 UID，仅开放状态、工作区读取、已启用的外部代理列表、会话操作和相关事件。现有 TCP API 沿用 bearer 或浏览器会话鉴权。这样主控端无需持有远端 gateway 的全局令牌。运行时 ID 用于防止误路由，认证由 SSH 和 Unix 账户承担。 [主机密钥策略](https://man.openbsd.org/ssh_config.5#StrictHostKeyChecking) · [Unix 对端凭据](https://man7.org/linux/man-pages/man7/unix.7.html) · [现有认证](../../crates/gateway/src/server/auth.rs)

代价是远端需要支持新监听，且 SSH 服务端须允许对应转发。当前仓库仅启动 TCP 服务。若要优先支持已部署的旧版本，可保留原方案的回环 TCP 隧道和远端凭据管理。首期只实现选定的传输。遇到策略拒绝时应报告当前阶段和可确认的原因。 [现有监听](../../crates/api-server/src/server.rs#L174) · [sshd 转发策略](https://man.openbsd.org/sshd_config.5#AllowStreamLocalForwarding)

### 连接状态与重试

在控制端 gateway 内按 `runtime_id` 串行处理状态变化。网络 I/O 在可取消的子任务中执行，断开命令可以立即使当前尝试失效。连接任务管理前台 SSH 子进程、HTTP 客户端、订阅和唯一的重试计时器，业务请求可并发。为保证子进程可回收，禁用 SSH 后台派生和对外部控制套接字的复用。远端事件流复用 `connect_events` 的单次连接逻辑，重试交给连接任务。 [单次订阅](../../crates/gateway/src/client.rs#L644) · [现有 EventPump 重连](../../crates/gateway/src/client.rs#L957)

| 事件 | 处理和可见结果 |
| --- | --- |
| 点击连接 | `offline → connecting`。同目标并发点击共享结果。每次尝试分配唯一 ID，对 SSH、服务握手、同步三个阶段分别设置超时。 |
| 隧道开始监听 | 通过隧道请求 `GET /api/v1/gateway/status`。建议为远端接口增加 `runtime_id`、`boot_id` 和协议版本。校验绑定与兼容性，建立订阅并刷新目录后进入 `ready`。 |
| 请求到达远端 | 握手之后的请求携带预期运行时与启动 ID，远端在分发前校验。运行时变更则阻止写入并要求重新绑定，同一运行时重启则重新握手、同步。 |
| 断流、无心跳或子进程退出 | 撤销旧尝试，暂停新写入。若通过现有隧道重新握手成功，只重建订阅与快照。暂时不可达时进入 `backoff`，加入随机抖动并限制重试次数与间隔。明确的鉴权、身份或协议错误及重试耗尽进入 `blocked`，显示原因。 |
| 用户断开、删除或修改路由 | 先撤销尝试 ID、取消重试，再停止订阅、回收该次 SSH 子进程和套接字。迟到的回调只能清理本次资源。回到 `offline`，等待显式连接。远端会话由独立的停止操作控制。 |

当前 `GatewayStatus` 提供进程信息、版本和事件序号。新增字段属于拟议契约。OpenSSH 的 `ExitOnForwardFailure` 可以检测监听建立失败，目标服务是否可用仍需实际请求确认。 [当前状态结构](../../crates/gateway/src/proto.rs#L505) · [转发失败语义](https://man.openbsd.org/ssh_config.5#ExitOnForwardFailure)

### 断线后先核对结果

| 场景 | 恢复规则 |
| --- | --- |
| 重新订阅 | 先订阅远端 ACP 事件，再读取会话列表和打开的 `SessionDetail`。拉取期间收到变更时标记相应会话待刷新，合并后补读。持久化事件按运行时、会话和 `event.seq` 去重。流式片段用于临时显示，结束后用落库内容替换。 [会话快照](../../crates/acp/src/manager.rs#L857) · [历史主键](../../crates/acp/src/storage.rs#L115) |
| 事件积压 | 远端专用 SSE 可直接订阅 `AcpManager`，筛选允许的事件。订阅溢出时发出重新同步通知。控制端给转发事件附上来源，再用本地事件序号分发。全局 SSE 序号随进程重置，跨启动重新取快照。 [ACP 订阅](../../crates/acp/src/manager.rs#L545) · [事件总线](../../crates/gateway/src/hub.rs#L83) |
| 新建会话或发送提示后丢失响应 | 显示“结果待确认”，只自动重试读取。已有 `turn_id` 时查历史及 `queued_prompts`。缺少回执时刷新列表和详情，保留未决状态。相同文本可能是两次独立操作。若将来支持自动重放，需远端持久化请求 ID，并与写入一起提交。 [提示受理](../../crates/gateway/src/server/acp.rs#L367) · [排队逻辑](../../crates/acp/src/manager.rs#L1522) |
| 发出取消时轮次已切换 | 现有取消接口作用于当前轮次。建议远端详情返回 `active_turn_id`，取消时带上 `expected_turn_id`。在同一把会话锁下比对并取得该轮取消句柄，失配时返回冲突并刷新。该轮的审批任务已经监听对应的取消信号，按轮取消时避免清空整个会话的审批。 [取消实现](../../crates/acp/src/manager.rs#L2031) · [审批等待](../../crates/acp/src/manager.rs#L4119) |
| 远端进程重启 | 已落库历史可重新读取。ACP 启动时会将上次的活动状态重置为 `stopped`，等待中的提示保存在内存。重连后依据远端返回值显示会话、队列与待审批项。 [启动清理](../../crates/acp/src/storage.rs#L352) · [内存队列](../../crates/acp/src/manager.rs#L237) |

## 接入前先修正的契约问题

1. **Rust 客户端路径和回执。** `GatewayClient` 的基地址已含 `/api/v1`。与本机 OpenAPI 对照，15 处 ACP 路径拼接后都多了一层前缀。ACP 方法使用 `/acp/...`，由基地址统一提供前缀。补一个走真实客户端的集成测试。给提示请求增加返回 `{turn_id, queued}` 的方法，保留已有返回 `()` 的包装给现有调用者。 [基地址](../../crates/gateway/src/client.rs#L102) · [客户端路径](../../crates/gateway/src/client.rs#L747) · [提示方法](../../crates/gateway/src/client.rs#L825) · [路由挂载](../../crates/gateway/src/server/router.rs#L211)
2. **丢失事件的通知。** 服务端 `lag` 帧没有 `id`。GUI 解析器会丢弃它，Rust 解析器也先要求数字 ID，消费循环还会过滤旧序号。两端应在普通帧解析和去重之前处理 `lag`，触发重新同步。现有 ACP 到全局总线的桥在接收积压时直接跳过，需向下游传递失同步信号。 [服务端帧](../../crates/gateway/src/hub.rs#L173) · [ACP 桥](../../crates/gateway/src/hub.rs#L281) · [Rust 解析](../../crates/gateway/src/client.rs#L926) · [GUI 解析](../../apps/gui/src/gateway.ts#L279)

## 验证与交付顺序

**本机已验证。** 使用隔离的 OpenSSH 10.6p1 客户端和 `sshd`、临时密钥与模拟服务。Axum 0.8.9 和 reqwest 0.13.5 经同一 SSH 连接同时处理 REST 与 SSE。服务缺失或转发被拒时 SSH 进程仍存活。本机测试中，`AllowStreamLocalForwarding` 与 `AllowTcpForwarding` 均为 `local` 时转发成功，任一项为 `no` 时失败。模拟服务替换后，预期运行时检查拒绝旧客户端写入。另一次模拟中服务已接受 POST，客户端只收到断连。直接调用本仓库 GUI 解析器，确认无 ID 的 `lag` 返回 `null`。

**落地验收。** 先验证上述客户端契约，再接主机只读浏览，最后打开 ACP 写操作。以下场景需用实际 gateway 和测试主机验证。

- 两次并发连接只建立一个受管隧道。握手中断开并立刻重连，旧回调晚到时新连接保持可用。主动断开后无残留进程或定时器。
- 两台主机和本地均有同名路径，一台主机有两个工作区。切换标签、打开文件与发送消息均落在选定的工作区。旧数据湖绑定维持原执行位置。
- 在提示执行、排队和等待审批时分别中断 SSH，再连接后核对实际状态。模拟回执丢失、取消晚到、事件积压、远端重启，验证无自动重复提交、无跨轮取消且历史收敛。

后续可按同一主机归属接入远端 Git 写入、文件编辑、交互式 PTY 和自动安装升级。HPC 作业的提交、查询与取消交给对应调度器。若直接引入上游代码，随复制部分保留版权与许可声明。 [Orca MIT 许可](https://github.com/stablyai/orca/blob/88fb53d14b4cb77160f08faf75b64e0c92aae360/LICENSE)

## 首期使用

1. 在远端 Unix 主机的 Autonomics 用户账户下执行 `AUTONOMICS_REMOTE_EXPORT=1 autonomics serve`。已运行的服务需要带该环境变量重新启动。运行时 ID 位于状态目录下的 `remote/runtime-id`，套接字位于同目录的 `remote/gateway.sock`。启动日志记录两者，默认状态目录是 `~/.autonomics`。
2. 在控制端 **设置 → 远程主机** 新增主机，填入控制端账户配置的 OpenSSH 别名、远端运行时 ID 和套接字绝对路径。SSH 需要使用已验证的主机密钥、可非交互登录的凭据以及允许本地 Unix 套接字转发的服务器配置。
3. 点击 **Connect** 后等待 `ready`，再点击 **Workspaces** 读取远端目录。连接中断后显示“正在重连”，网关最多重试五次。持续在线 30 秒后重置退避。点击“断开”会停止重试。**Remove host** 删除本地登记并释放 SSH 连接。

首期界面列出远端已有工作区。ACP 远端写入与事件订阅对应后续交付项。

在仓库根目录执行 `python3 scripts/test-remote-host-reconnect.py`，可用隔离的本机 OpenSSH 服务端复现 TCP 断开、自动恢复、恢复后读取工作区，以及主动断开取消重试。
