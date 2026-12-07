# Wiki 信息索引与结构化查询设计

状态为候选基础设施设计，尚未实施。认知增强首期用现有 Wiki、阅读器和 Agent 验证竞争解释核查。结构化存储、DSL 和 SQL 依据具体的信息整理与复用需求单独推进。 [生物医学智能增强系统设计](knowledge-centric-entries_zh.md)

## 1. 核心设计

Wiki 词条是有稳定身份和版本的**信息索引**。一个词条可以同时提供研究者阅读的 Markdown、小型结构化记录、带出处的关系以及保存的查询。词条 UUID 是正式地址，标题供浏览和文本链接使用。词条可从问题页、文献阅读器、Agent、API 和分析工作流进入。

结构化能力的首个交付可用一篇问题词条承接现有文献集合，验证一类从论文核验过的观察是否值得反复使用。研究者可以按分析单位、样本量单位和核验状态筛选，并把结果与原文、判断修订关联。**同一个词条的收录清单可以由人维护，筛选视图可以随数据更新，支撑已采用判断的证据可以固定到版本。**

当前 Wiki 已具备词条 UUID、正文、别名、标签、链接、引文、附件和版本，结构化查询首期在这些能力旁增量实现。文献库仍负责文章、附件和标注，分析系统负责运行及产物，数据目录负责可取回的数据包版本。 [Wiki 存储](../../crates/wiki/src/storage/turso_wiki_storage.rs) · [运行记录](../../crates/dag-core/src/dag/history.rs) · [数据包清单](../../crates/data-catalog/src/model.rs)

```mermaid
flowchart LR
    accTitle: Wiki 信息索引的读写路径
    accDescr: 界面和 Agent 通过领域命令修改 Wiki，使用 DSL 或只读 SQL 查询已授权的数据，文献和分析资料仍由来源模块提供。
    clients["Wiki 界面 · Agent · API 客户端"] --> commands["领域命令 · 校验与版本"]
    commands --> storage["Wiki · 词条、记录、关系与历史"]
    clients --> query["查询 · DSL 与只读 SQL"]
    storage --> query
    sources["来源 · Bib、VFS、分析和数据目录"] --> query
```

## 2. 数据模型

### 实体、记录和链接

| 对象 | 拟议存储 | 身份与约束 |
|---|---|---|
| 词条 | 现有 `entries`，增加单调递增的 `revision` | 现存 UUID 保持有效。词条视图由实际包含的内容决定，同一词条可同时有笔记、文献清单和研究观察 |
| 结构化记录 | `wiki_records` 保存 `record_id`、`entry_id`、模式、记录修订、状态与出处，具体业务字段由版本化的类型表保存 | 一条记录属于一个词条，标题或排序变化不影响引用。跨词条复用可引用原记录及修订。首期类型表为 `wiki_study_observations_v1`，由代码注册字段和校验规则 |
| 研究判断 | `wiki_claims` 保存 `claim_id`、`entry_id`、当前表述与适用范围 | 首期界面围绕一条当前判断。每条观察关联同词条内的 `claim_id`，保留形成和修订判断时所用的记录版本 |
| 组织与引用关系 | `wiki_entry_parents` 保存一级父关系，`wiki_literature_memberships` 保存词条与文献的多对多关系，`wiki_record_sources` 记录结构化观察的来源 | 父关系禁止成环。收录唯一键为词条 UUID 加文献身份，顺序和用途属于关系。正文 Wiki 链接与引文沿用现有索引 |
| 来源引用 | `wiki_source_refs` 保存 `kind`、来源空间、稳定对象 ID、可得的来源修订和类型化定位 | 文章按库和 `article_id` 定位。附件证据带附件 ID 及标注或页码锚点。分析产物带运行和输出 ID。引用缺失或失联时保留历史标识，以来源适配器的当前权限和状态解析 |
| 视图与固定结果 | `wiki_saved_views` 保存 DSL、模式版本、参数与显示配置，`wiki_result_snapshots` 保存查询版本、绑定参数和有序记录修订清单 | 动态视图按当前数据刷新。固定结果作为可引用的版本，保留当时读取的来源修订和可核验状态 |

模式注册表负责字段类型、可筛选和可排序字段、必填约束、枚举与默认投影。首期新增记录类型走代码和数据库迁移。对外以 `GET /schemas` 暴露模式和可用运算符，给 GUI 生成字段控件，也给 Agent 做参数发现。类型表是业务字段的权威存储，全文索引和 SQL 视图从权威数据派生。模式有破坏性变化时创建新版本，并保留旧版本可读的迁移路径和固定结果所需的字段解释。

### 研究观察记录

`study_observations_v1` 的一行是**一个来源对一个队列、终点和比较的观察**。用 `record_id` 单独定位。同一篇论文可有多条观察。缺少可信的队列归并信息时 `cohort_id` 留空，按队列计数时不将未知值计为一个独立队列。

| 字段 | 首期语义 |
|---|---|
| `observation_id`、`entry_id`、`claim_id`、`revision` | 观察 ID 使用 `record_id`。记录可按所属词条和判断定位，修订代表记录状态 |
| `source_ref` | 指向文献及其可核验位置，读取方通过来源服务跳转。候选记录可以有来源未核验的标记 |
| `cohort_id`、`design`、`endpoint`、`comparison` | 表达研究设计和比较粒度。队列归并要求明确出处，队列是否独立按核验范围说明 |
| `analysis_unit`、`sample_size`、`sample_size_unit` | 分析单位和样本量的计数单位分别保存。例如以供者为分析单位的文章也可能只报告细胞数 |
| `effect_measure`、`effect_value`、`effect_unit`、`ci_lower`、`ci_upper` | 可选的报告数值。按明确的效应量类型和单位筛选。首期保留报告口径，不隐式转换或合并不同效应量 |
| `stance`、`verification`、`field_availability` | 立场描述对本条判断的支持、反对或限定。核验状态区分候选与已核实；字段缺失原因可标注为未报告、待核验或不适用 |

候选抽取建议与已采用判断有独立状态。研究者确认或修订观察时，保留字段来源及核验决定。数据集或大型结果表以稳定数据包、文件或产物引用接入，结构化表只保存用于发现和核查的小型记录。权限撤回后仍可显示通用的不可读取状态。需要重放时按固定来源修订取回，有版本缺口时明确报告。 [文献修订](../../crates/bib-base/src/reliability.rs) · [VFS 授权](../../crates/vfs/src/authorized.rs)

## 3. 写入与版本

所有领域写入经 `WikiHandle` 向 worker 提交。词条正文和关系、记录变更、涉及的修订、变更历史和本地索引在同一个 Wiki 事务内更新。版本用于并发判断，时间戳用于展示。现有正文编辑接口保留，在服务端通过同一写入路径更新词条修订，单独编辑正文会保留结构化记录和文献清单。 [Wiki worker](../../crates/wiki/src/service.rs) · [现有 REST 接口](../../crates/api-server/src/wiki.rs)

- **单词条命令。** 新命令带 `expected_entry_revision`。修改现有记录时同时检查记录身份和归属。多项操作一同提交或一同失败。修订不符返回 `409` 与可读取的当前修订。回收站中的词条需要恢复后才能再编辑。
- **幂等。** 对同一身份和词条使用 `request_id` 记录提交结果。相同请求重交得到对应结果，同键换内容返回冲突。再次返回结果也先执行授权。
- **查询驱动的批量修改。** 先预览命中的稳定 ID、修订与拟执行操作，再提交显式列表。首期单次提交限一个词条。跨库入库与收录通过可恢复的多步操作处理，后文定义切换条件。
- **历史与恢复。** 保留现有 Markdown 版本。统一修订记录正文版本标识与结构变更前后的记录或关系修订，可重建结构化状态。恢复生成新修订，保留已有判断、执行与审阅历史。旧版本在增加结构化数据之前的状态可按原接口读取，旧版正文恢复默认只恢复正文；恢复整份词条需要显式选择支持结构化历史的修订。

例如，向 `POST /api/v1/wiki/entries/{entry_id}/commands` 提交一条文献收录动作。

```json
{
  "request_id": "e217168d-5f80-4c27-962a-54a491d74838",
  "expected_entry_revision": 7,
  "operations": [
    {
      "op": "add_literature_member",
      "source": { "kind": "article", "library_id": 1, "article_id": "article-42" },
      "role": "background",
      "note": "记录队列来源和纳入标准"
    }
  ]
}
```

首次添加改变词条修订，响应包含 `entry_revision` 和新增关系的稳定 ID。已收录时，`add_literature_member` 保留顺序、用途和备注；这些字段可用专门的修改命令显式更新。

首版支持添加、更新和移除收录关系，创建和修订观察记录，以及更新判断。词条回收时保留记录与关系并从普通查询排除，恢复后重新可读。永久删除按现有清理策略执行，其他有权读取的词条若仍引用其历史标识，显示不可取回。

## 4. 查询和 API

以下路径以 `/api/v1/wiki` 为前缀。既有 `/search` 继续提供正文、标题和别名搜索。结构化查询在明确的数据粒度上执行。

| 接口 | 用途 | 首版行为 |
|---|---|---|
| `GET /schemas` | 发现模式和字段 | 返回已注册模式、版本、类型、字段运算符及默认排序 |
| `GET /entries/{id}/records` | 读取词条记录 | 分页，支持指定模式，可用稳定记录 ID 跳转 |
| `POST /query` | 执行 JSON DSL | 返回有类型的行、记录身份、修订、可授权的出处和下一页游标 |
| `POST /entries/{id}/commands` | 精确写入 | 版本校验、幂等、事务提交和写入结果 |
| `POST /entries/{id}/views`、`PUT /views/{id}`、`POST /views/{id}/run` | 保存并执行 DSL | 维护定义与参数。更新定义时按视图修订检查冲突。用户可从词条切换清单或视图 |
| `POST /views/{id}/snapshots` | 固定实际选定的记录 | 保存所选记录及修订、排序、查询和来源修订，返回可引用 ID |
| `POST /sql` | 后续只读 SQL 试点 | 受限的表、函数、参数和查询资源，支持连接和聚合 |

### 查询语义

DSL 首期支持 `and`、`or`、`not`、`eq`、`in`、范围与判空。类型校验发生在执行前。`scope.entry_id` 指定根词条，`scope.include_descendants` 默认 `false`，启用时沿显式父关系展开。条件在同一条记录上求值，遇到空值时仅判空条件可直接命中，否定未知值仍为未知。排序含稳定 ID 作为最后一项。游标绑定规范化查询、参数、排序、索引修订和权限范围。相关数据或权限变化时，提示重新查询。固定结果支持独立分页，每次读取继续执行当前授权。

```json
{
  "version": 1,
  "from": "study_observations_v1",
  "scope": { "entry_id": "0837ca91-7795-4269-8ba2-267cfa726a51" },
  "filter": {
    "and": [
      { "field": "verification", "op": "eq", "value": "verified" },
      { "field": "analysis_unit", "op": "eq", "value": "donor" },
      { "field": "sample_size_unit", "op": "eq", "value": "donor" },
      { "field": "sample_size", "op": "is_not_null" }
    ]
  },
  "select": ["observation_id", "cohort_id", "sample_size", "source_ref"],
  "limit": 50
}
```

模板返回 `schema`、`index_revision`、`rows` 和 `next_cursor`。每行都有用于复核的 `record_id`、`entry_id`、`revision`，选择 `source_ref` 时返回来源和定位。保存视图采用查询定义的修订。固定结果接受显式选中的记录修订或仍有效的查询范围，超出固定结果规模时返回明确错误。引用大范围分析数据可改用数据目录中的固定数据版本。

### 只读 SQL

运行时为每次请求建立受限的 DataFusion 会话，按授权注册 `wiki.entries`、`wiki.claims`、`wiki.study_observations_v1` 和 `wiki.literature_memberships` 等视图。在服务端绑定查询参数，校验逻辑计划和函数。限制扫描记录、返回行、运行时间、内存和并发，支持取消。首期按指定词条范围查询，验证耗时与下推后再扩展跨范围的查询。

```sql
SELECT claim_id, COUNT(DISTINCT cohort_id) AS cohort_count
FROM wiki.study_observations_v1
WHERE entry_id = $1
  AND verification = 'verified'
  AND analysis_unit = 'donor'
  AND sample_size_unit = 'donor'
  AND sample_size IS NOT NULL
GROUP BY claim_id
ORDER BY cohort_count DESC, claim_id
```

SQL 与 DSL 使用同一套授权行、类型和版本契约。上例的队列数能通过同条件的明细筛选返回具体观察，便于核查聚合。SQL 层只挂载明确提供的关系视图，文件和数据包由有权限的宿主在显式接入时解析。可以复用仓库中已有的版本化 Bib 查询契约和 DataFusion 节点隔离会话模式。 [Bib 查询契约](../../crates/bib-types/src/search.rs) · [DataFusion SQL 节点](../../crates/node-bundles/nodes-sql/src/sql_node.rs)

## 5. 执行路径、索引与权限

- `crates/wiki` 负责模式、领域命令、持久化、正文和结构化索引。首期按 `(entry_id, verification, analysis_unit, record_id)` 支持观察筛选，按词条和判断查询明细，文献收录另有反向索引。依据试用中的查询计划决定额外索引。
- `crates/runtime` 装配文献、附件、VFS 和分析来源适配器。结构化查询优先下推所需的列、范围和谓词，只为结果当前页装载详情。独立的查询读取路径必须看到已提交的结构事务，长查询不占用 Wiki 写 worker。统计索引代际、查询读取行数和执行耗时。
- `crates/api-server` 与 Gateway 提供 REST、鉴权和可调用的查询入口。首期沿用现有工作区访问规则，源对象通过所属模块的授权访问。词条查询和来源授权在联接、聚合和分页**之前**生效，避免计数、缓存和结果游标暴露受限数据。固定结果和导出仍按当前访问权解析；无法授权的来源不进入聚合。保留在词条中由用户明确写入的正文按该词条的可见范围管理。 [Gateway 路由](../../crates/gateway/src/server/router.rs)
- GUI 在现有 Wiki 编辑器增加「相关文献」「记录」「视图」区域，实际有内容时显示。编辑记录可从表格或详情面板进入。Agent 先查模式，再查询和构造草稿；真正写入使用有版本的命令。

## 6. Bib Collection 迁移

1. **预演。** 选择一套有层级、跨组成员和全文请求的样本。先迁入 Wiki 试用区并保存 `(library_id, old_collection_id) → entry_id` 映射，保留 Zotero 键、显示名、状态和回收站信息。保留空集合和成员顺序。遇到旧名称与 Wiki 标题撞名时生成唯一的 Wiki 标题，树中保留原显示名。
2. **对账。** 逐库比较父子关系、直接成员、有序角色与备注、递归成员、未归档、全文请求和导出结果。范围过滤由 Gateway 将授权成员范围传给 Bib，在分页和排序前生效。归并和回收继续由 Bib 按明确来源状态通知或由查询时解析。关系保留可恢复的原历史证据。
3. **切换。** 以库为单位冻结旧写入或追齐增量后切换权威路径。旧 REST、Agent、DAG、导入导出与 Zotero 交换按映射进入 Wiki 语义。跨库入库加收录使用持久请求记录，能核查 Bib 和 Wiki 的提交状态并重试缺失步骤。依赖旧单事务语义的调用方先完成迁移，再为所在库切换。
4. **回退。** 故障时可恢复旧界面，用兼容层继续读取 Wiki 权威关系。需要将权威写入交回 Bib 时，先停止接收新的收录变更，将切换后产生的成员、关系元数据及层级差异回写并对账。旧表作为可验证的迁移依据保存。

现有 Collection 的关系元数据、范围检索和导入接口是兼容基线。 [集合操作](../../crates/bib-base/src/collections.rs) · [Bib 范围检索](../../crates/bib-base/src/search.rs) · [入库与导出](../../crates/api-server/src/bib_transfer.rs)

## 7. 立项条件、实施与验收

先在现有 Wiki 与 Agent 的实际使用中记录有多少次重复抽取、手工筛选和跨词条汇总。只有当可复用记录的录入与核验成本低于累积节省的整理成本，或能消除对后续工作有实质影响的遗漏与重复计数时，再实施相应的结构化能力。SQL 单独检验跨词条关联与汇总的需求。

| 顺序 | 交付 | 验收 |
|---|---|---|
| 1 | 增量 schema、词条修订、单词条命令、收录关系及一组真实旧集合的迁移预演 | 老 Wiki 库升级后 Markdown、引文、版本和附件仍可读取。覆盖同名集合、跨组成员、重试、并发写入、回收与恢复 |
| 2 | 一种研究观察模式、API、词条表格、查询 DSL 和保存视图 | 验证同一论文多条观察的条件不会串行，能区分供者数和细胞数、未报告和待核验，结果可打开原文。动态视图反映修改，已固定结果可回看旧记录版本 |
| 3 | Bib 各入口兼容并按库切换 | 对照迁移前后的文献范围、计数、全文请求与导出。在 Bib 已提交而 Wiki 未提交时模拟中断，恢复后只补一次归档；演练切换后的回退 |
| 4 | SQL 只读试点和结果对比 | DSL 明细与等价 SQL 使用同一范围和数据时结果一致。校验权限变化后的分页、固定结果和聚合，记录执行耗时、扫描量和查询对桌面编辑响应的影响 |

结构化能力如进入试用，以步骤 1 和 2 作为首个交付。用户从原文录入观察、写一句判断、筛出已核验的供者分析，并固定一份能回到原文的证据清单。试用前用代表性材料建立整理、核验、再次使用的成本基线，另记录查询延迟、扫描量和 Wiki 写入耗时。用这些结果评价信息整理与技术开销，认知收益按产品设计中的判断评估单独衡量。
