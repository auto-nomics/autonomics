# autonomics / agentik

[English](README.md) | [中文](README_zh.md)

Autonomics 是一个围绕 LLM 智能体构建的生物医学科研助手。它聚焦于信息整合：检索与阅读文献、维护文献库、编写与维护 wiki、在手稿中沉淀知识，以及通过虚拟文件系统管理文件。智能体运行在一个常驻守护进程中，终端 UI、桌面/Web GUI 与无头 CLI 共用同一个守护进程。统计分析等重计算工作交给外部工具；本仓库不自带分析引擎。

根 Cargo 工作空间是一个活跃的科研代码库：API 与配置路径仍可能变化。

## TUI 演示

智能体在 TUI 中读取 100 条模拟预测。模型 A 的准确率更高，模型 B 的平衡准确率排第一。当假阴性的代价是假阳性的五倍时，A 的总代价为 41，B 为 19。

![Autonomics TUI 比较两个分类器的准确率、平衡准确率与错误代价](docs/demos/model-benchmark.gif)

[Asciinema 录制](docs/demos/model-benchmark.cast) · [示例数据](docs/demos/model-benchmark.csv)

## 系统契约

系统分为四个平面：

- **模型驾驶舱**：常驻 gateway 守护进程、流式对话、持久记忆，以及受约束的多智能体树。
- **证据平面**：生物医学与文献 API、统一文献检索、全文存储、文献库记录与 wiki，同处一个运行时。
- **文件平面**：覆盖本地与可选 S3/OSS 挂载的虚拟文件系统、allowlist 资源下载器，以及以 VFS 文件形式保存的手稿。
- **界面**：终端 UI、桌面/Web GUI、无头 CLI 与版本化 HTTP API，全部连接同一个守护进程。

Autonomics 不是通用聊天应用，也不是单体流水线。智能体不持有主机凭据：它们通过运行时暴露的工具行事。

## 系统架构

![系统架构](docs/diagrams/architecture.png)

瘦前端连接一个常驻守护进程。`autonomics serve` 持有 `RuntimeHost`，作为全部状态的唯一写入者：启动时恢复已持久化的智能体布局，在 `127.0.0.1:8765` 上提供 REST + SSE（Bearer 令牌保护，支持 `Last-Event-ID` 重放），并在前端退出后让智能体继续运行。守护进程需显式启动（`autonomics serve`，启动前先用 `autonomics prepare` 准备守护进程的本地前置条件）；TUI 与 `autonomics run` 只连接守护进程，从不自行拉起——直接运行 `autonomics` 会打印入门指南。

```text
Ratatui TUI（瘦客户端）   ──REST/SSE──▶  gateway 守护进程（`autonomics serve`）
桌面 / Web GUI                                127.0.0.1:8765 · Bearer 令牌
无头 CLI（`autonomics run`）                   EventHub 重放 · 智能体在前端退出后继续运行
        |                                              |
        └──────────── events ────────────── RuntimeHost（唯一写入者）
  以 /root 为根的智能体树 …… 守护进程启动时恢复
        |
        ├── 智能体，各有一种 kind
        |     文献、文献库、wiki、手稿、记忆
        |     spawn_agent + delegate_to（委派是唯一的
        |       智能体间通道：父 → 直接子）
        |
        v
  ToolFunction 调用
        ├── 文献库、发现、文献 API
        ├── wiki 与手稿工具
        ├── vfs 工具（本地与远端域）
        └── 资源下载（allowlist）

共享数据平面：
  VFS (OpenDAL) -> 本地与可选 S3/OSS 挂载
  本地嵌入模型 -> 文献库语义检索
```

## 智能体

智能体构成一棵以 `/root` 为根的树。每个智能体恰有一种 kind，kind 决定其系统提示与工具集。编排受到刻意约束：通信只能委派，且严格为父 → 直接子；智能体只能看到自己、父智能体与子智能体。委派是一等记录，带有状态（pending/running/completed/interrupted/failed），并在守护进程重启后保留。六个宿主工具是 `spawn_agent`、`delegate_to`、`get_agent_info`、`list_agents`、`get_agent_history` 与 `interrupt_agent`。

## 自我改进

### Wiki 中的技能

技能是普通 wiki 词条中的可复用流程。智能体用 `wiki_search` / `wiki_get` 发现技能，判断适用性后用现有工具执行；curator 通过普通的 wiki 编辑与版本历史维护它们。没有独立的技能模块、安装目录、技能工具集、发布流程或面板。已有的 SKILL.md 内容可以交给 curator 并入词条；旧目录既不会被自动导入，也不会被删除。

## 能力地图

| 领域 | 主要 crate | 提供什么 |
| --- | --- | --- |
| 模型编排 | `agentik-sdk`、`agentik-types`、`agentik-proc`、`agentik-core`、`agentik-network`、`runtime` | 流式 LLM 客户端、工具 schema 与调用、持久记忆、智能体 kind 与 profile、仅委派的多智能体拓扑，以及同步转异步的宿主。 |
| 知识 | `wiki`、`manuscript-core`、`manuscript-engine`、`writing-types` | 带 cell、检索、附件与智能体工具的 wiki；引文从文献库解析的 LaTeX 手稿。 |
| 文献 | `arxiv`、`biorxiv`、`openalex`、`crossref`、`embase`、`europepmc`、`semantic-scholar`、`bib-types`、`bib-base` | 统一文献检索与发现、文献库、全文存储与抽取，以及 BibTeX/RIS/Markdown/CSL 导出。 |
| 数据基础设施 | `vfs`、`resource-downloader`、`text-embedding` | 基于 OpenDAL 的 VFS、allowlist 下载与本地文本嵌入。 |
| 科研数据客户端 | `eutils`、`allen-brain`、`cellxgene`、`hca`、`hcl`、`scea`、`scp`、`hubmap`、`tabula-sapiens`、`tisch`、`htan`、`kpmp`、`nemo`、`opengwas`、`gwascatalog-sdk`、`opentargets`、`chembl`、`uniprot`、`string-sdk`、`enrichr-sdk`、`kegg`、`reactome`、`ensembl`、`rcsb`、`alphafold`、`interpro`、`pubchem`、`protocolio`、`clinicaltrials` | PubMed/Entrez/GEO、Allen Brain Cell Types、NeMO Analytics、CZ CELLxGENE Discover、Human Cell Atlas、Human Cell Landscape、Single Cell Expression Atlas、Broad Single Cell Portal、HuBMap、Tabula Sapiens、TISCH2、Human Tumor Atlas Network、Kidney Precision Medicine Project、OpenGWAS、GWAS Catalog、Open Targets、ChEMBL、UniProt、STRING、Enrichr、KEGG、Reactome、Ensembl、RCSB、AlphaFold、InterPro、PubChem、protocols.io 与 ClinicalTrials.gov 的 SDK 与智能体工具。 |
| 界面 | `apps/autonomics`、`gateway`、`api-server`、`headless`、`apps/gui`、`acp` | 常驻 gateway 守护进程、流式终端对话、无头 CLI 执行、`/api/v1` HTTP API、桌面/Web GUI，以及供外部编辑器使用的 ACP 端点。 |

## 工作空间结构

```text
autonomics/
├── apps/
│   ├── autonomics/               终端应用与 CLI 子命令
│   ├── gui/                      桌面外壳与 Web 界面
│   ├── bib-connector/            文献库的浏览器连接器
│   └── vscode-bridge/            面向 ACP 客户端的编辑器桥接
├── crates/
│   ├── agentik-*/                LLM SDK、类型、过程宏、运行时、网络
│   ├── gateway/, headless/       常驻守护进程与无头 CLI 执行
│   ├── api-server/               版本化 HTTP API
│   ├── runtime/                  RuntimeHost 与共享智能体基础设施
│   ├── vfs/                      基于 OpenDAL 的虚拟文件系统与 vbash 工具
│   ├── bib-*, wiki/              文献库与 wiki
│   ├── manuscript-*, writing-types, research-protocol
│   ├── text-embedding/           本地嵌入 provider
│   └── ...                       科研 API SDK 与支撑 crate
├── tools/                        Zotero 全文抽取器及其测试 fixture
├── docs/                         设计文档与专题指南
├── infra/                        本地对象存储测试环境（Garage）
└── scripts/                      安装脚本与文献库基准脚本
```

每用户状态存于 `~/.autonomics`：智能体、文献库与 wiki 的 SQLite/Turso 数据库、gateway 令牌，以及 `vfs.toml`。

## 快速开始

### 安装预编译二进制

无需重新构建即可安装平台二进制：

```bash
curl --fail --location https://raw.githubusercontent.com/auto-nomics/autonomics/main/scripts/install.sh | bash
```

脚本下载匹配的 Linux 或 macOS 二进制，校验 `SHA256SUMS`，并安装到 `~/.local/bin`。可用 `AUTONOMICS_INSTALL_DIR` 覆盖安装位置，用 `AUTONOMICS_VERSION=v0.1.0` 固定版本，或用 `AUTONOMICS_REPO=owner/repo` 指向 fork。

### 构建并运行

前置要求：

- Rust 1.96，由 `rust-toolchain.toml` 钉定；可复现构建使用已检入的 `Cargo.lock`。
- 用于原生依赖的 C/C++ 编译器。
- 可选：用于手稿编译的 XeLaTeX。
- 桌面/Web GUI 需要 Node.js 24（见 `apps/gui`）。

```bash
git clone --recurse-submodules <repository-url>
cd autonomics
cargo run -p autonomics
```

首次完整工作空间构建规模很大。若默认 target 目录不合适，可设置 `CARGO_TARGET_DIR=/path/to/target`。

二进制名为 `autonomics`；不带子命令时打印入门指南：

```bash
autonomics                         # 探测 + 就绪指南（无副作用）
autonomics prepare [--check]       # 准备守护进程的前置条件（仅校验）
autonomics tui                     # 交互式终端前端（需要守护进程）
autonomics serve --daemon          # 启动分离模式的 gateway 守护进程
autonomics serve status | stop | restart  # 查看 / 停止 / 重启守护进程
autonomics run "..." --json        # 经守护进程的一次无头提问
autonomics cache refresh-opengwas
autonomics bib list
```

使用 Cargo 时把子命令放在 `--` 之后，例如：

```bash
cargo run -p autonomics -- run "总结最近关于 BMI 的 GWAS meta 分析。" --json
```

### 配置运行时

模型服务商在 TUI（Select model）或经 gateway 的 model-config API 配置，存储在应用数据库中。内置服务商预设包括 Aliyun Bailian、DeepSeek、MiMo、MiniMax、Moonshot、OpenAI/ChatGPT、OpenRouter、SenseNova、StepFun 与 Z.ai，也支持自定义 Anthropic 兼容端点。模型按智能体以 `provider:model` 选择，也可以选一个可命名的策略组（`group:<id>`），把多个模型按顺序主备或加权分流路由——见[设计说明](docs/design/model-strategy-groups.md)。

科研 API 凭据必须存在于进程环境中。请在 shell 或服务定义中导出变量。以 [`.env.example`](.env.example) 为模板，只为你使用的服务提供凭据。常见示例：

- `OPENGWAS_TOKEN`
- `OPENALEX_API_KEY`
- `EUTILS_API_KEY`
- `PROTOCOLS_IO_ACCESS_TOKEN`
- `EMBASE_API_KEY`、`EMBASE_INSTTOKEN` 及相关 Embase token
- `UMLS_API_KEY`
- `MINERU_API_KEY`（PDF 全文抽取）

默认状态存于 `~/.autonomics`，下载文件存于 `~/.autonomics/data`，VFS 挂载从 `$AUTONOMICS_STATE_DIR/vfs.toml` 读取。用 `AUTONOMICS_STATE_DIR`、`AUTONOMICS_DATA_DIR`、`AUTONOMICS_BIB_DB` 重定位状态。

### 使用本地 HTTP API

gateway 守护进程默认在 `127.0.0.1:8765` 上提供 GUI、Swagger UI 与 `/api/v1` API。可用 `AUTONOMICS_HTTP_API_ADDR` 覆盖地址。`/api/v1` 路由需要凭据：Bearer 令牌（来自 `~/.autonomics/gateway.token`，若设置了 `AUTONOMICS_HTTP_API_TOKEN` 则以它为准）或浏览器会话 Cookie。浏览器只需把令牌 POST 一次到 `/api/session` 换取 Cookie——令牌本身不会出现在页面、JS 全局变量或 console 里。若服务暴露到回环之外，请设置一个固定的 `AUTONOMICS_HTTP_API_TOKEN`，这样守护进程重启后令牌不变。

```bash
curl http://127.0.0.1:8765/api/health
curl 'http://127.0.0.1:8765/api/v1/bib/articles?query=gwas&limit=10'
```

API 还提供实时智能体控制（`/api/v1/agents…`）、SSE 事件流（`/api/v1/events`）、wiki（`/api/v1/wiki…`）与 VFS（`/api/v1/vfs…`）。前端开发工作流见 [docs/api-server_zh.md](docs/api-server_zh.md)。

## 开发

```bash
# 只编译全部测试目标，不运行测试。
cargo test --workspace --no-run

# 聚焦测试循环。
cargo test -p agentik-core
cargo test -p runtime
cargo test -p gateway
cargo test -p api-server
cargo test -p bib-base
cargo test -p wiki
cargo test -p vfs

# 格式化与 lint。
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
```

部分测试调用在线公共 API 或需要凭据。外部资源测试标记为 `#[ignore]`；仅当依赖可用时用 `cargo test -- --ignored` 显式运行。

## 文档索引

多数专题指南同时提供中文版（`*_zh.md`）与英文原版。

### 平台与基础设施

- [SDK 指南](docs/sdk_zh.md)：消息、流式、服务商适配器、工具、文件、批处理与用量。
- [智能体运行时](docs/agent-runtime_zh.md)：智能体循环、上下文、记忆、生命周期与编排。
- [工具编写](docs/tool-authoring_zh.md)：类型化 `ToolFunction` 输入与生成的 schema。
- [Gateway 架构设计](docs/design/gateway-architecture.md)：常驻守护进程、线协议与多前端设计。
- [Headless 运行模式设计](docs/headless-run-design.md)：`autonomics run`、`RunEvent` 契约与退出码。
- [VFS 设计](docs/vfs.md)：域地址、挂载与并发写。
- [模型策略组](docs/design/model-strategy-groups.md)：顺序主备与加权分流。
- [以知识为核心的词条](docs/design/knowledge-centric-entries_zh.md)与 [wiki 作为信息索引](docs/design/wiki-information-index_zh.md)。
- [本地基础设施](infra/README.md)：Garage 对象存储测试环境。

### 文献、文献库与知识

- [文献检索路线图](docs/literature-search-roadmap_zh.md)及 P1–P5 设计文档 `docs/literature-search-*`。
- [Zotero 对齐](docs/zotero-alignment.md)、[标注](docs/zotero-annotations.md)、[集合](docs/zotero-collections.md)、[阅读模式](docs/zotero-reading-mode.md)。
- [PMC 全文存储](docs/pmc-fulltext-storage.md)。
- [手稿工作区](docs/engineering/manuscript-workspace.md)与[写作系统设计](docs/writing-system-design.md)。

### 科研工作流

- [TUI 指南](docs/tui_zh.md)
- [API Server（HTTP API）](docs/api-server_zh.md)

## 范围与边界

- 外部 API 行为、速率限制、凭据、数据集可用性与服务条款仍由调用方负责。
- 智能体通过运行时暴露的工具行事，不持有 git、registry 或主机文件系统凭据。
- KEGG 供学术使用；非学术使用需要相应的 KEGG 许可。
- 数据集与模型 checkpoint 携带各自条款；在生产或商业工作中使用前请查阅。
- 本系统是科研软件，不是经认证的临床或监管决策系统。

## 许可证

工作空间元数据为继承它的 Autonomics 包声明 MIT 许可；当前未检入独立的顶层许可证文件。Vendored 的第三方软件保留其上游许可。数据集与模型 checkpoint 携带各自条款。

## 中央资源下载

Agent 可以通过 `resource_download` 工具下载 allowlist 内的 HTTP(S) 文件。共享下载器由 `state_dir/resource-downloader.toml` 配置；文件缺失时默认拒绝所有来源。策略支持 host/子域和路径前缀、目标路径限制、大小上限、跳转重校验、SHA-256 校验以及后台进度。也可以在同一配置中声明由宿主管的 S3/OSS profile，Agent 只引用 profile，不接触凭据。
