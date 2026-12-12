//! Cell:知识库的最小单位。
//!
//! 一篇词条是 cell 的容器(标题、别名、标签挂在词条上),正文由有序的
//! cell 组成。cell 存在独立的 `wiki_cells` 表里,是正文的事实来源;
//! 词条的 `content` 列只是全部 cell 的拼接投影,检索、双向链接、版本
//! 快照继续建立在投影上,因此不必为 cell 重写这些能力。
//!
//! 每种 cell 实现 [`CellKind`],负责结构化正文(`Body`)与存储正文之间的
//! 编解码。存储正文一律是 Markdown,这样投影直接可读。

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::markdown::{LinkKind, Parser};
use crate::storage::error::Result;

/// 一类 cell。
pub trait CellKind {
    /// 路由与 API 用的类型名。
    const NAME: &'static str;
    /// 结构化正文。
    type Body: Clone + Serialize + DeserializeOwned;

    /// 存储正文 → 结构化正文。
    fn decode(content: &str) -> Result<Self::Body>;
    /// 结构化正文 → 存储正文(Markdown)。
    fn encode(body: &Self::Body) -> Result<String>;
}

/// Markdown cell:正文就是 Markdown,原样存取。
pub struct MdCell;

impl CellKind for MdCell {
    const NAME: &'static str = "md";
    type Body = String;

    fn decode(content: &str) -> Result<String> {
        Ok(content.to_string())
    }

    fn encode(body: &String) -> Result<String> {
        Ok(body.clone())
    }
}

/// 计划 cell 的一个步骤。步骤在 cell 内按 `title` 标识,所以同一 cell
/// 里标题唯一。步骤不存状态:状态由挂在它下面的任务推导。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PlanStep {
    /// 步骤文字,可含 `[[词条]]` 链接。
    pub title: String,
    /// 步骤文字里的 wiki 链接目标(规范化后的词条名)。
    #[serde(default)]
    pub targets: Vec<String>,
}

/// 计划 cell 的结构化正文。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct PlanBody {
    pub steps: Vec<PlanStep>,
    /// 步骤之外的自由文字,原样保留。
    pub notes: String,
}

/// 计划 cell:正文是一个 Markdown 清单,每步一行。
pub struct PlanCell;

impl CellKind for PlanCell {
    const NAME: &'static str = "plan";
    type Body = PlanBody;

    fn decode(content: &str) -> Result<PlanBody> {
        let parser = Parser::new();
        let mut steps = Vec::new();
        let mut notes = Vec::new();
        for line in content.lines() {
            let text = line.trim_start().strip_prefix("- [").and_then(|rest| {
                rest.trim_start()
                    .strip_prefix(']')
                    .and_then(|rest| rest.strip_prefix(' '))
            });
            let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else {
                notes.push(line);
                continue;
            };
            let targets = parser
                .extract_links(text)
                .into_iter()
                .filter(|link| link.kind == LinkKind::Wiki)
                .map(|link| link.target)
                .collect();
            steps.push(PlanStep {
                title: text.to_string(),
                targets,
            });
        }
        Ok(PlanBody {
            steps,
            notes: notes.join("\n").trim().to_string(),
        })
    }

    fn encode(body: &PlanBody) -> Result<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out = String::new();
        for step in &body.steps {
            let title = step.title.trim();
            if title.is_empty() {
                return Err(crate::storage::error::Error::Unknown(
                    "a plan step needs a title".into(),
                ));
            }
            if title.contains(['\r', '\n']) {
                return Err(crate::storage::error::Error::Unknown(
                    "a plan step title must fit on one line".into(),
                ));
            }
            if !seen.insert(title) {
                return Err(crate::storage::error::Error::Unknown(format!(
                    "plan step {title:?} appears twice; steps are identified by title"
                )));
            }
            out.push_str("- [ ] ");
            out.push_str(title);
            out.push('\n');
        }
        if !body.notes.trim().is_empty() {
            out.push('\n');
            out.push_str(body.notes.trim());
            out.push('\n');
        }
        Ok(out)
    }
}

/// 已注册的类型名。
pub const CELL_KINDS: &[&str] = &[MdCell::NAME, PlanCell::NAME];

/// 已解码的 cell 正文,按类型取用。
#[derive(Clone, Debug, PartialEq)]
pub enum CellBody {
    Md(String),
    Plan(PlanBody),
}

impl CellBody {
    /// 按类型名解码存储正文。
    pub fn parse(kind: &str, content: &str) -> Result<Self> {
        match kind {
            PlanCell::NAME => Ok(Self::Plan(PlanCell::decode(content)?)),
            // 没有已知类型认领的正文都按 Markdown 读。
            _ => Ok(Self::Md(MdCell::decode(content)?)),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Md(_) => MdCell::NAME,
            Self::Plan(_) => PlanCell::NAME,
        }
    }

    pub fn as_json(&self) -> serde_json::Value {
        match self {
            Self::Md(text) => serde_json::json!(text),
            Self::Plan(plan) => serde_json::json!(plan),
        }
    }
}

/// 按 `kind` 编码一份结构化正文;未知类型名返回 `None`。
pub fn encode_json(kind: &str, body: &serde_json::Value) -> Option<Result<String>> {
    match kind {
        MdCell::NAME => Some(
            serde_json::from_value::<String>(body.clone())
                .map_err(Into::into)
                .and_then(|text| MdCell::encode(&text)),
        ),
        PlanCell::NAME => Some(
            serde_json::from_value::<PlanBody>(body.clone())
                .map_err(Into::into)
                .and_then(|plan| PlanCell::encode(&plan)),
        ),
        _ => None,
    }
}

/// 存储里的一行 cell。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Cell {
    pub id: String,
    pub position: i64,
    pub kind: String,
    /// 存储正文(Markdown)。
    pub content: String,
}

/// 待写入的 cell:没有 `id` 的会分到新 id。
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct CellInput {
    #[serde(default)]
    pub id: Option<String>,
    pub kind: String,
    pub content: String,
}

/// 给待写入的 cell 定稿:类型必须已注册,id 缺省则新分、重复则拒绝。
/// 空 cell 也会保存,但不计入词条正文。位置按给出顺序编号。
pub fn materialize(cells: &[CellInput]) -> Result<Vec<Cell>> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(cells.len());
    for (position, cell) in cells.iter().enumerate() {
        if !CELL_KINDS.contains(&cell.kind.as_str()) {
            return Err(crate::storage::error::Error::Unknown(format!(
                "unknown cell kind {:?}",
                cell.kind
            )));
        }
        let id = match cell
            .id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            Some(id) => id.to_string(),
            None => uuid::Uuid::new_v4().to_string(),
        };
        if !seen.insert(id.clone()) {
            return Err(crate::storage::error::Error::Unknown(format!(
                "cell id {id:?} appears twice"
            )));
        }
        out.push(Cell {
            id,
            position: position as i64,
            kind: cell.kind.clone(),
            content: cell.content.clone(),
        });
    }
    Ok(out)
}

/// 词条正文 = cell 按顺序以空行拼接。
pub fn project<'a>(cells: impl IntoIterator<Item = &'a Cell>) -> String {
    cells
        .into_iter()
        .map(|cell| cell.content.trim())
        .filter(|content| !content.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// 整篇正文被从 cell 之外改写后(旧编辑器、agent 工具、版本回滚),把现有
/// cell 对齐到新正文:文字仍原样存在的非 Markdown cell 原位保留,其余文字
/// 重新切成 Markdown cell。这样整篇写入不会抹掉计划 cell。
pub fn reconcile(cells: &[Cell], content: &str) -> Vec<CellInput> {
    let mut kept: Vec<(usize, usize, &Cell)> = Vec::new();
    let mut cursor = 0;
    for cell in cells.iter().filter(|cell| cell.kind != MdCell::NAME) {
        let text = cell.content.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(at) = content[cursor..].find(text).map(|at| at + cursor) {
            kept.push((at, at + text.len(), cell));
            cursor = at + text.len();
        }
    }
    // An edit that rewrites the whole body typically yields one Markdown cell;
    // it keeps the id of the single Markdown cell it replaced.
    let single_md = match cells
        .iter()
        .filter(|cell| cell.kind == MdCell::NAME)
        .collect::<Vec<_>>()[..]
    {
        [only] => Some(only.id.clone()),
        _ => None,
    };
    let mut out = Vec::new();
    let mut start = 0;
    let mut md_used = false;
    let push_md = |out: &mut Vec<CellInput>, text: &str, md_used: &mut bool| {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let id = if !*md_used && single_md.is_some() {
            *md_used = true;
            single_md.clone()
        } else {
            None
        };
        out.push(CellInput {
            id,
            kind: MdCell::NAME.into(),
            content: trimmed.to_string(),
        });
    };
    for (from, to, cell) in &kept {
        push_md(&mut out, &content[start..*from], &mut md_used);
        out.push(CellInput {
            id: Some(cell.id.clone()),
            kind: cell.kind.clone(),
            content: cell.content.clone(),
        });
        start = *to;
    }
    push_md(&mut out, &content[start..], &mut md_used);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(id: &str, kind: &str, content: &str) -> Cell {
        Cell {
            id: id.into(),
            position: 0,
            kind: kind.into(),
            content: content.into(),
        }
    }

    #[test]
    fn plan_round_trips_through_markdown_and_keeps_links() {
        let plan = PlanBody {
            steps: vec![
                PlanStep {
                    title: "复核 [[结论]] 的样本量".into(),
                    targets: vec![],
                },
                PlanStep {
                    title: "写 [[讨论|讨论部分]]".into(),
                    targets: vec![],
                },
            ],
            notes: "本计划覆盖第二阶段。".into(),
        };
        let content = PlanCell::encode(&plan).unwrap();
        let decoded = match CellBody::parse(PlanCell::NAME, &content).unwrap() {
            CellBody::Plan(plan) => plan,
            other => panic!("expected a plan, got {other:?}"),
        };
        assert_eq!(decoded.steps[0].title, "复核 [[结论]] 的样本量");
        assert_eq!(decoded.steps[0].targets, vec!["结论".to_string()]);
        assert_eq!(decoded.notes, "本计划覆盖第二阶段。");
        assert_eq!(PlanCell::encode(&decoded).unwrap(), content);
    }

    #[test]
    fn markdown_is_unchanged_and_plans_reject_duplicate_steps() {
        assert_eq!(
            CellBody::parse("md", "- [ ] an ordinary checklist\n").unwrap(),
            CellBody::Md("- [ ] an ordinary checklist\n".into())
        );
        let duplicate = PlanBody {
            steps: vec![
                PlanStep {
                    title: "同一步".into(),
                    targets: vec![],
                },
                PlanStep {
                    title: "同一步".into(),
                    targets: vec![],
                },
            ],
            notes: String::new(),
        };
        assert!(PlanCell::encode(&duplicate).is_err());
    }

    #[test]
    fn a_whole_body_edit_keeps_plan_cells_and_resplits_the_rest() {
        let cells = vec![
            cell("m1", "md", "开头"),
            cell("p1", "plan", "- [ ] 复核 [[结论]]\n"),
            cell("m2", "md", "结尾"),
        ];
        assert_eq!(project(&cells), "开头\n\n- [ ] 复核 [[结论]]\n\n结尾");

        let edited = "开头改过了\n\n- [ ] 复核 [[结论]]\n\n结尾\n\n新增一段";
        let out = reconcile(&cells, edited);
        let shape: Vec<(&str, Option<&str>, &str)> = out
            .iter()
            .map(|cell| {
                (
                    cell.kind.as_str(),
                    cell.id.as_deref(),
                    cell.content.as_str(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                ("md", None, "开头改过了"),
                ("plan", Some("p1"), "- [ ] 复核 [[结论]]\n"),
                ("md", None, "结尾\n\n新增一段"),
            ]
        );

        // The common case, a single Markdown cell rewritten whole, keeps its id.
        let single = vec![cell("m1", "md", "旧正文")];
        let out = reconcile(&single, "新正文");
        assert_eq!(out[0].id.as_deref(), Some("m1"));
        assert_eq!(out[0].content, "新正文");

        // A plan cell whose text was removed is gone, not resurrected.
        assert_eq!(reconcile(&cells, "完全不同的正文")[0].kind, "md");
        assert_eq!(reconcile(&cells, "完全不同的正文").len(), 1);
    }
}
