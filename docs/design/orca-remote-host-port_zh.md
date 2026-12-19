# Orca 远程主机实现与 Autonomics 移植方案

建议每个 SSH 目标只由一个对象决定何时连接、重试和断开。连接中断时，客户端把执行结果标为待确认，重连后向远端查询。独立执行器负责远端工作目录和计算任务。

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

## Autonomics 独立执行器

Agent、ACP 会话和模型配置由本机管理。远端执行器通过 SSH 转发的 Unix 套接字提供工作区目录、任务提交、状态、日志和取消。每个任务的 UUID 在启动前写入远端状态目录。SSH 重连后使用同一 UUID 查询任务。执行器重启时将无法确认的活动任务标记为 `unknown`。

1. 使用 `cargo build --release --locked -p autonomics-executor` 构建，将二进制安装到远端 SSH 登录账户下。
2. 创建执行器的 TOML 配置，替换示例路径，并在该账户的服务管理器下运行 `autonomics-executor serve --config /home/research/executor.toml`。

   ```toml
   state_dir = "/home/research/.autonomics-executor"

   [[workspaces]]
   id = "project"
   name = "Research project"
   root_path = "/home/research/project"
   ```

3. 停用用于旧远程导出的 Gateway 实例。在本机设置中登记启动输出中的执行器 ID 和套接字路径，以及 OpenSSH 别名。新登记保存在 `remote-executors.json`，旧登记文件用于留档。
4. 连接后可浏览执行器配置中的工作区。本机受认证的 HTTP API 在 `/api/v1/hosts/{id}/jobs/{job}` 提供 PUT 提交和 GET 查询，`/logs` 支持按 `stream` 和字节偏移读取，`/cancel` 接受 POST。提交体包含 `workspace_id` 和 `argv`，由调用者生成并保留任务 UUID。命令以远端账号权限运行。

在仓库根目录运行 `python3 scripts/test-remote-host-reconnect.py`，使用真实 OpenSSH 的隔离实例验证连接、任务执行及恢复。


## 本机 Agent 会话授权

在会话检查器的 **MCP 服务器 → 远程执行授权** 中，选择已连接的执行器和工作区，授权给当前会话。会话启用 MCP 后，支持 HTTP MCP 的 Agent 在启动时获得 `autonomics-remote`。升级前已启动的会话通过重启接入该服务。目标授权在本机 Gateway 重启后重新设置。

Agent 从 `remote_list_hosts` 和 `remote_list_workspaces` 获取已授权目标。调用 `remote_exec` 或 `remote_job_cancel` 时，用户在本机对话中确认本次操作。审批卡片展示目标、工作目录和参数，会话的自动批准设置只应用于原有工具。撤销工作区会关闭该会话对该目标的访问以及待处理审批。已启动的任务可以通过本机任务 API 查询或取消。

`remote_job_status` 和 `remote_job_logs` 读取当前会话创建的任务。日志返回 `next_offset`，后续调用从该偏移继续。提交回执丢失时，先按原任务 ID 查询，再使用 `remote_exec` 的 `retry_job_id` 和原参数请求一次新的审批。
