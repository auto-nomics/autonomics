# 文献库内的 LaTeX 手稿工作区

手稿的主数据是多文件 LaTeX 源码，不再是 `writing-types::Document` 结构树。工作台的文献区域新增 **LaTeX 手稿** 入口，采用文件树 / 源码编辑 / PDF 预览的布局，引用来自同一文献库。

## 使用流程

1. 在文献区打开「LaTeX 手稿」，创建项目。默认包含 `main.tex` 与 `references.bib`。
2. 编辑源码，使用保存按钮或 Ctrl/Cmd+S 保存。可以增加章节文件并用 `\input{...}` 引用，上传图表作为项目附件。
3. 打开「文献库与引用」，搜索并点击文献，向源码插入 `\cite{<引用键>}`。引用键就是文献系统的 citekey(如 `smith2024a-k3x9`),与 wiki 引用和 agent 文献工具用的是同一个;agent 也直接用它写 `\cite{}`。不需要单独的"同步引用"步骤。
4. 让智能体读取项目并直接修改源码（`manuscript_edit` / `manuscript_write`），每次修改按文件版本号做 compare-and-swap，并记入版本历史。
5. 点击「编译」。先保存本地修改，再由内嵌 Tectonic 的隔离 worker 编译保存的项目快照。PDF、日志、诊断和来源版本一并保存。
6. 使用版本历史查看和恢复源码。面板上半部分是**项目历史**(每次保存即一次 git 提交,可展开看每个文件的改动、可把整个项目恢复到某次提交),下半部分是当前文件的单文件版本。恢复都生成新版本，不删除后续历史。PDF 和源码 ZIP 可导出。

## 数据与协作边界

- `manuscript-core`：持久化项目、源码、附件、不可变版本、编译记录。项目聚合使用 compare-and-swap，避免静默覆盖。二进制附件独立存储，项目原子发布附件引用。
- 版本控制(git):快照存储之上,每个项目另有一个裸仓库 `history.git`(`manuscript-core/src/git_history.rs`,进程内 libgit2,依赖 `git2`,不调用 `git` 命令、不涉及远端和凭据)。快照仍是当前状态和 compare-and-swap 的唯一事实来源;每次快照发布后在仓库里提交一次,树就是项目目录(源码、附件二进制、`.autonomics/project.json` 记录标题/主文件/附件映射),作者取 actor,说明取保存说明,内容没变则不提交。已有项目在第一次提交时按 `history.json` 把过去的逐文件历史重放成提交。
- 提交提供三件事:`GET /manuscripts/{id}/history/git`(线性时间线,从分支尖往回读)、`GET …/history/git/{commit}`(该提交改了哪些文件、统一差异、前后全文)、`POST …/history/git/{commit}/restore`(整个项目恢复到该提交,带 `expected_snapshot` 防止覆盖期间别人的保存;内容不同的文件各生成一个新版本,附件复用不可变 blob)。编译产物不进 git。仓库只在 VFS 映射到本地目录时可用,否则退回仅逐文件历史。
- `BibShared.manuscripts`：由文献管理基础设施拥有并共享；所有手稿数据由共享 VFS 保存，根目录为 `/manuscripts`；项目列表通过扫描项目目录生成，不使用 Turso 索引。
- `api-server::manuscripts`：已有认证边界下的 `/bib/manuscripts` API,列表和详情附带 `cited_count`(正文里可解析的引用键数)。HTTP 人工编辑固定记录 `human`，不信任请求中传入的作者字段。
- `runtime::manuscript_tools`：`manuscript_list/read/create/edit/write/compile`。作者来自真实 agent path。`manuscript_edit` 按唯一匹配替换局部文本，`manuscript_write` 新建或整体替换文件；两者都必须带上刚读取到的文件版本号，版本不一致即拒绝写入，不会覆盖较新的人工或其他 agent 修改。GUI 中已打开的文件被 agent 改动后，再次保存会走版本冲突对照流程。
- 参考文献条目:编译(含 agent 的 `manuscript_compile` 和源码导出)时扫描所有 `.tex` 里实际出现的 `\cite` 类命令,按引用键去文献库取条目,只在编译快照里并入 `references.bib`,项目里不保存库条目的副本。项目内手写的 `.bib` 条目保留;与库 citekey 同名时库条目优先并给出警告。正文引用了库和项目 `.bib` 都没有的键时编译直接失败,诊断里列出具体的键。早期稿件的 `ref<哈希>` 键不做迁移,仍通过项目留存的文章列表解析。正文有引用却没有任何 `\bibliography{...}`(或手写的 `thebibliography`)时,编译快照会在主文件 `\end{document}` 前自动补上 `\bibliographystyle{unsrt}` 和 `\bibliography{references}`,并在诊断里给出一条 info;已有 `\bibliographystyle` 则只补 `\bibliography`。文档自己声明了 `\bibliography{refs}` 时,库条目并入 `refs.bib`。这些都只改快照,项目文件不动。
- 实时预览与同步:预览区连续滚动,按需渲染页面。光标在源码里移动时,用本次构建的 SyncTeX 映射(`output.synctex.gz`,随构建记录的 `synctex_base64` 下发)滚到对应的 PDF 位置并高亮一下;只做源码到 PDF 的单向定位。开启实时预览后(默认开启,预览区工具栏的闪电按钮可关),输入停顿约 1.2 秒就把未保存的文本作为草稿编译:`POST /compile` 带 `{draft: {路径: 内容}}`,结果直接返回(`pdf_base64`、`synctex_base64`),不落盘,不替换项目自己的构建;草稿编译失败时保留上一份 PDF,只把按钮标红,构建日志里能看错误。
- 预览乱码:pdf.js 渲染中文需要 CMap 和标准字体资源,由 `components/pdf-assets.ts` 打包并在页面侧取用;缺了这些资源时嵌入的 CJK 字体翻译失败,只剩零散西文(下载的 PDF 本身是好的)。
- 编辑器(`Monaco`):识别 `\cite{}` 里的每个引用键并高亮;悬停显示文献库记录(库中没有则提示),Ctrl/Cmd+点击或 F12 在文献库打开该文献;在引用列表里输入时按前缀补全库内 citekey,未解析的键即时标红。服务端对应 `GET /manuscripts/citekeys/search` 和 `GET /manuscripts/citekeys/resolve`。编辑器配色由 `components/editor/monaco-theme.ts` 从 CSS 设计变量派生。
- GUI 本地草稿与服务器版本分开保存，冲突时保留草稿并展示对照。人工确认基线后才能重新保存。会话级草稿恢复保留原始版本号，关闭标签后重新打开仍可恢复编辑；恢复不会绕过冲突检查。
- 当前不提供批注或修改建议审阅；版本对照只用于本地草稿与服务器版本的冲突恢复。不声称具备 Overleaf 的实时多人光标、字符级 CRDT、完整 SyncTeX 双向定位或 Word 协作功能。

## VFS 文件协议（v1）

```text
/manuscripts/
  <project-id>/
    project.json                    # protocol=1、generation、snapshot
    snapshots/<snapshot-id>/
      metadata.json                 # 项目、文件版本、附件映射
      history.json                  # 源文件历史与删除记录
      files/
        main.tex
        references.bib
        figures/figure.png          # 完整可编译的源码与附件目录
    builds/<build-id>/
      build.json                    # 状态、诊断、源码版本、创建时间
      compile.log
      output.pdf                    # 仅构建产生 PDF 时存在
      output.synctex.gz             # 源码行到 PDF 位置的映射(引擎产出时存在)
    latest-build.json                # 最近完成的构建 ID
  history.git/                      # 裸仓库:整个项目的提交历史(见下)
  assets/<asset-id>                  # 不可变附件版本
```

`project.json` 是项目提交入口。保存先写入一个新的完整快照，成功后对该清单做 compare-and-swap。源码正文只放在 `.tex` / `.bib` 等文件中，`metadata.json` 中的当前正文为空；历史正文保存在 `history.json`。扫描时忽略尚未发布清单的目录；已发布但损坏的项目会报错，不会当成空项目。

读取项目、导出和编译均固定使用清单指向的同一个快照。快照目录不可原地修改；外部工具应通过手稿 API 提交修改，或者遵循完整快照加清单发布协议。共享 VFS 句柄及其 clones 内的并发写入受到协调；当前不支持多个独立进程同时写入同一项目根目录。存储后端需要支持 VFS 的原子替换（rename）能力。未提交快照和旧快照暂不自动回收。

独立 `ManuscriptStore::open(directory)` 直接将传入目录作为本地 VFS 根目录，项目保存在其 `manuscripts/` 子目录。无共享 VFS 的 `BibShared` 使用文献库数据库同级的 `manuscripts-vfs/` 目录。运行时使用已经挂载的共享 VFS。测试使用临时 VFS。

## 编译与部署

`manuscript-engine` 链接官方 Tectonic Rust 内核，包含 XeTeX、BibTeX、xdvipdfmx。应用重启自身的内部 worker 入口执行编译，正式 CLI 与桌面入口在初始化运行时前分派该模式，不依赖系统安装的 `tectonic` 命令，也不会回退为假成功。

当前隔离执行支持 Linux Landlock。首次使用需要下载固定版本的 TeX 支持资源，之后复用缓存；离线资源与自定义 bundle 的配置及构建依赖见 [编译器说明](../../crates/manuscript-engine/README.md)。没有支持的隔离能力或缺少资源时，界面显示具体编译错误。

编译使用独立临时目录、禁用 shell escape、限制文件访问、时间与资源使用；取消请求会终止 worker。HTTP 与智能体共享编译并发限制。每个 PDF 都绑定构建时的完整源码和附件版本。

## 存储边界

手稿模块没有 Turso 依赖、数据库表、旧库导入器或数据库路径配置。启动不再读取 `.manuscripts.db` 或旧 `writing.db`；已有 VFS 项目继续按文件协议读取。旧数据库文件不会自动删除。文献库本身仍保留自己的数据库，与手稿存储分开。

## 验证入口

- `cargo test -p manuscript-core --lib`
- `cargo test -p api-server --lib manuscripts`
- `cargo test -p runtime --lib manuscript_`
- `AUTONOMICS_MANUSCRIPT_WORKER="$PWD/target/debug/autonomics-manuscript-worker" cargo test -p api-server --lib real_http_compile_persists_pdf_with_source_and_asset_revisions -- --ignored --nocapture`（先构建 worker；真实 HTTP 编译与持久化 PDF）
- `cargo test -p manuscript-engine --test embedded -- --ignored --nocapture`（真实 Tectonic，首次需要网络资源）
- `cd apps/gui && npm run build`
- `cd apps/gui && npm run test:manuscripts`（HTTP fixture 驱动，真实 Monaco 与 PDF.js 渲染）

设计参考：[版本历史](https://www.overleaf.com/learn/latex/Using_the_History_feature)、[Tectonic Rust driver](https://docs.rs/tectonic/0.17.0/tectonic/driver/index.html)。
