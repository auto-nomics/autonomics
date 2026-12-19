# Orca 远程主机源码分析与 Autonomics 移植设计

源码基准为 `stablyai/orca@5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e`。以下结论来自该提交的静态阅读。已安装的 Orca 版本及真实 SSH 连接行为尚未做运行时比对。

## Orca 如何管理和连接主机

Orca 有两种远程入口。SSH target 用于通过用户已有的 SSH 登录管理主机及其 Orca 服务。Remote Orca Server 则由操作者先启动，再作为独立 runtime 配对。通过 SSH 安装的 managed server 也会建立 runtime environment，但 SSH target 和 environment 仍有各自的身份与生命周期。[SSH worktrees](https://github.com/stablyai/orca/blob/main/docs/site/content/docs/ssh.mdx) · [Remote servers](https://github.com/stablyai/orca/blob/main/docs/site/content/docs/remote-servers.mdx)

| 环节 | 源码行为 | 证据 |
| --- | --- | --- |
| 保存与导入 | Electron 主进程注册 CRUD。存储按 target ID 管理连接配置，新增分配 generation，更新已有记录保留 generation。配置选择器枚举 SSH alias（含 Include），导入时重新读取配置，结合 `ssh -G` 解析有效 HostName、端口、用户、身份文件和代理选项。 | [CRUD](https://github.com/stablyai/orca/blob/5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e/src/main/ipc/ssh/ssh-target-crud-handlers.ts) · [存储](https://github.com/stablyai/orca/blob/5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e/src/main/ssh/targets/ssh-connection-store.ts) · [配置选择器](https://github.com/stablyai/orca/blob/5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e/src/main/ssh/config/ssh-config-host-picker.ts) |
| SSH 登录 | 主进程按 target ID 复用已连接 transport。连接尝试依据目标和认证能力选择系统 OpenSSH 或 `ssh2`，并处理代理、主机密钥校验及凭据回退。测试连接有独立入口，已有进行中的连接时会等待其结果。 | [连接管理器](https://github.com/stablyai/orca/blob/5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e/src/main/ssh/connection/ssh-connection-manager.ts) · [认证与传输选择](https://github.com/stablyai/orca/blob/5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e/src/main/ssh/connection/ssh-connection-attempt.ts) · [连接 IPC](https://github.com/stablyai/orca/blob/5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e/src/main/ipc/ssh/ssh-connection-handlers.ts) |
| 工作区可用 | 上层按目标合并同时发起的连接请求。SSH 连通后还要选择服务路由并确认 managed server 的服务状态，之后才向 UI 发布连接结果。managed server 部署事务关联 SSH target generation，隧道以 environment ID 管理，支持复用、重建、关闭以及验证。旧 relay 的桥接路径承担既有会话迁移。 | [上层连接流程](https://github.com/stablyai/orca/blob/5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e/src/main/ipc/ssh/ssh-connect-flow.ts) · [部署事务](https://github.com/stablyai/orca/blob/5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e/src/main/managed-server/lifecycle/orcad-runtime-deployment.ts) · [隧道管理](https://github.com/stablyai/orca/blob/5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e/src/main/managed-server/lifecycle/orcad-managed-tunnel-manager.ts) |
| 断线与重连 | 重连采用退避，耗尽后发布失败。主动断开先记录用户意图再清理 transport，阻止断线回调重新拨号。连接世代和上层 attempt 检查会拦截过期回调，防止已删除或断开的目标被标记为在线。 | [重连逻辑](https://github.com/stablyai/orca/blob/5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e/src/main/ssh/connection/reconnect/ssh-connection-reconnect.ts) · [上层连接流程](https://github.com/stablyai/orca/blob/5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e/src/main/ipc/ssh/ssh-connect-flow.ts) |

## Autonomics 首版范围

首版是桌面主机列表、OpenSSH 隧道以及一个活动远端网关。远端由操作者部署并用 `autonomics serve` 启动，默认监听远端 `127.0.0.1:8765`。通过隧道复用网关的 REST、SSE 和 Bearer 鉴权。第一版支持 SSH agent 或已配置好非交互认证的 alias。图形化 MFA、自动部署和升级、旧 relay、WSL、项目迁移与跨主机聚合留到后续阶段。此设计按 Orca 的行为重新实现，固定提交的根许可证为 MIT，若后续直接引入上游代码，保留相应版权与许可证声明。[Orca LICENSE](https://github.com/stablyai/orca/blob/5095fb1e1aa50ce89881ed7e6e4ec0aa2e8b118e/LICENSE)

| Autonomics 入口 | 改动 |
| --- | --- |
| [Electron 主进程](../../apps/gui/electron/main.cjs) 和 [preload](../../apps/gui/electron/preload.cjs) | 在独立模块保存 host 记录和管理 SSH 子进程。preload 只提供固定的 list、save、remove、test、connect、disconnect 和状态订阅，主进程验证参数与调用来源。保留现有本地网关启动路径。 |
| [系统设置](../../apps/gui/src/features/system/config.tsx) | 增加主机表单与连接状态。区分认证失败、主机密钥错误、隧道故障、网关不可达和网关鉴权失败。显示 SSH alias 与网关端口，凭据只在保存时传给主进程。 |
| [网关客户端](../../apps/gui/src/gateway.ts) 与 [SSE](../../apps/gui/src/gateway-stream.ts) | 使用当前目标下的网关 URL。首版让本地打包 UI 通过 Electron 管理的同源转发访问活动网关。切换时关闭旧订阅、取消旧请求并重新初始化缓存与流游标，避免跨主机混合数据。 |
| [Rust 网关](../../crates/gateway/src/daemon.rs) 与 [路由](../../crates/gateway/src/server/router.rs) | 复用现有启动、状态探测和 SSE。通过已鉴权的 `GET /api/v1/gateway/status` 验证端到端就绪并读取版本。首版联调用同版本网关，兼容范围由后续明确的协议版本契约确定。 |

### 数据和生命周期

1. 主机记录保存 `id`、`label`、`sshAlias` 和 `remoteGatewayPort`，按 ID 管理和原子更新。先支持手动填写 alias，连接时由 OpenSSH 读取用户当前配置。单独保存网关 token，使用 Electron `safeStorage` 并在无可用系统凭据后端时仅保留于内存。状态、日志和列表接口省略 token。
2. 主进程以参数数组启动系统 `ssh`，建立显式绑定到本地回环的端口转发。验证 alias、限制端口值、启用 `ExitOnForwardFailure` 和 keepalive、保留 OpenSSH 主机密钥校验。首版鉴权无交互时返回可诊断错误，由用户在受信任环境中完成首次主机信任或解锁密钥。
3. 状态顺序为 `disconnected → connecting → connected`，意外断链转 `reconnecting` 或 `failed`。测试使用独立临时隧道并在结束后清理。相同 host 的重复 Connect 共用一次尝试，异步结果提交前校验 attempt generation。断开、删除、切换或关闭应用先使旧尝试失效，再释放子进程和订阅。断开只影响客户端，远端 daemon 由操作者管理。
4. Bearer 仅由主进程绑定到当前 host 的明确转发端点，禁止跨源重定向携带凭据。同源转发限定为工作台所需的通路，并保留 SSE 流式传输。现有原生文件操作检查的是网关地址是否回环，但 SSH 转发也呈现为回环地址。连接上下文必须显式标记本地或远端，远端路径禁止交给本机原生文件操作。

### 实施与验收顺序

1. 实现主进程 registry、独立探测和连接状态，先用可控子进程验证重复 Connect、取消、端口占用和退出清理。
2. 接入桌面工作台通路与设置页。用两个带不同数据的网关测试主机切换，包括旧 SSE 和慢请求在切换后抵达的情况。
3. 使用受控 SSH 测试主机跑通保存、探测、连接、REST 请求与 SSE 事件。覆盖 SSH 不可达、错误 token、已变更的主机密钥、网关停止和重启、主动断开后无自动重连，以及远端文件路径无法触发本机原生文件操作。
4. 通过首版验收后，再设计受管部署和更新。这个阶段复用 Orca 的安装与连接分层思路，将部署和运行时独立建模，并在升级前处理活跃会话、版本切换与回滚。
