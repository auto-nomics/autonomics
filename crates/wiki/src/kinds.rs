//! 词条类型(kind)。
//!
//! 存储层只有一张 `entries` 表、一个 `content` 文本列:版本快照、全文
//! 检索、双向链接、改名重写对这些一视同仁。类型不另开表、不加列,而是
//! 由正文自述 —— 第一行是类型标记,之后是该类型的编码正文。每种类型实现
//! [`EntryKind`],负责结构化正文(`Body`)与存储正文之间的编解码。
//!
//! 这样做的代价是类型标记对读者可见(原始 markdown 里有一行注释);
//! 换来的是任何类型都能走完词条的全部生命周期,而不必为它重写一遍存储。

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::markdown::{LinkKind, Parser};
use crate::storage::error::Result;

/// 一类词条:结构化正文与存储正文互转。
pub trait EntryKind {
    /// 路由与 API 用的类型名。
    const NAME: &'static str;
    /// 结构化正文。
    type Body: Clone + Serialize + DeserializeOwned;

    /// 这段存储正文是否属于本类型。
    fn matches(content: &str) -> bool;
    /// 存储正文 → 结构化正文。
    fn decode(content: &str) -> Result<Self::Body>;
    /// 结构化正文 → 存储正文。
    fn encode(body: &Self::Body) -> Result<String>;
}

/// 普通文本词条:正文就是 markdown,原样存取。
pub struct TextEntry;

impl EntryKind for TextEntry {
    const NAME: &'static str = "text";
    type Body = String;

    fn matches(_content: &str) -> bool {
        true
    }

    fn decode(content: &str) -> Result<String> {
        Ok(content.to_string())
    }

    fn encode(body: &String) -> Result<String> {
        Ok(body.clone())
    }
}

/// 计划词条第一行的类型标记;渲染后不可见。
pub const PLAN_MARKER: &str = "<!-- kind: plan -->";

/// 计划的一个步骤。步骤在计划内按 `title` 标识,所以同一计划里标题唯一。
/// 步骤不存状态:状态由挂在它下面的任务推导,计划与队列因此不会不一致。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PlanStep {
    /// 步骤文字,可含 `[[词条]]` 链接。
    pub title: String,
    /// 步骤文字里的 wiki 链接目标(规范化后的词条名)。
    pub targets: Vec<String>,
}

/// 计划词条的结构化正文。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct PlanBody {
    pub steps: Vec<PlanStep>,
    /// 步骤之外的自由文字,原样保留。
    pub notes: String,
}

/// 计划词条:正文是一个 markdown 清单,每步一行,可直接阅读和编辑。
pub struct PlanEntry;

impl EntryKind for PlanEntry {
    const NAME: &'static str = "plan";
    type Body = PlanBody;

    fn matches(content: &str) -> bool {
        content
            .trim_start_matches('\u{feff}')
            .starts_with(PLAN_MARKER)
    }

    fn decode(content: &str) -> Result<PlanBody> {
        let parser = Parser::new();
        let mut steps = Vec::new();
        let mut notes = Vec::new();
        for line in content
            .lines()
            .skip_while(|line| !line.contains(PLAN_MARKER))
            .skip(1)
        {
            let Some(text) = line
                .trim_start()
                .strip_prefix("- [")
                .and_then(|rest| rest.split_once("] "))
                .map(|(_, text)| text.trim())
            else {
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
            notes: notes.join("\n").trim_start_matches('\n').to_string(),
        })
    }

    fn encode(body: &PlanBody) -> Result<String> {
        let mut seen = std::collections::HashSet::new();
        for step in &body.steps {
            let title = step.title.trim();
            if title.is_empty() {
                return Err(crate::storage::error::Error::Unknown(
                    "a plan step needs a title".into(),
                ));
            }
            if !seen.insert(title) {
                return Err(crate::storage::error::Error::Unknown(format!(
                    "plan step {title:?} appears twice; steps are identified by title"
                )));
            }
        }
        let mut out = String::from(PLAN_MARKER);
        out.push_str("\n\n");
        for step in &body.steps {
            out.push_str("- [ ] ");
            out.push_str(step.title.trim());
            out.push('\n');
        }
        if !body.notes.trim().is_empty() {
            out.push('\n');
            out.push_str(body.notes.trim_end());
            out.push('\n');
        }
        Ok(out)
    }
}

/// 已解码的词条正文,按类型取用。
#[derive(Clone, Debug, PartialEq)]
pub enum EntryBody {
    Text(String),
    Plan(PlanBody),
}

impl EntryBody {
    /// 按类型标记解码。没有已知类型认领的正文都是文本词条。
    pub fn parse(content: &str) -> Result<Self> {
        if PlanEntry::matches(content) {
            Ok(Self::Plan(PlanEntry::decode(content)?))
        } else {
            Ok(Self::Text(TextEntry::decode(content)?))
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text(_) => TextEntry::NAME,
            Self::Plan(_) => PlanEntry::NAME,
        }
    }

    pub fn as_json(&self) -> serde_json::Value {
        match self {
            Self::Text(text) => serde_json::json!(text),
            Self::Plan(plan) => serde_json::json!(plan),
        }
    }

    pub fn storage_content(&self) -> Result<String> {
        match self {
            Self::Text(text) => TextEntry::encode(text),
            Self::Plan(plan) => PlanEntry::encode(plan),
        }
    }
}

/// 按 `kind` 编码正文;未知类型名返回 `None`。
pub fn encode_kind(kind: &str, body: &serde_json::Value) -> Option<Result<String>> {
    match kind {
        TextEntry::NAME => Some(serde_json::from_value::<String>(body.clone()).map_err(Into::into)),
        PlanEntry::NAME => Some(
            serde_json::from_value::<PlanBody>(body.clone())
                .map_err(Into::into)
                .and_then(|plan| PlanEntry::encode(&plan)),
        ),
        _ => None,
    }
}

/// 已注册的类型名,API 用它回答"有哪些词条"。
pub const KINDS: &[&str] = &[TextEntry::NAME, PlanEntry::NAME];

#[cfg(test)]
mod tests {
    use super::*;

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
        let content = PlanEntry::encode(&plan).unwrap();
        assert!(content.starts_with(PLAN_MARKER));
        let decoded = match EntryBody::parse(&content).unwrap() {
            EntryBody::Plan(plan) => plan,
            other => panic!("expected a plan, got {other:?}"),
        };
        assert_eq!(decoded.steps[0].title, "复核 [[结论]] 的样本量");
        assert_eq!(decoded.steps[0].targets, vec!["结论".to_string()]);
        assert_eq!(decoded.notes, "本计划覆盖第二阶段。");
        assert_eq!(
            EntryBody::Plan(decoded.clone()).storage_content().unwrap(),
            content
        );
    }

    #[test]
    fn text_stays_text_and_plans_reject_duplicate_steps() {
        let body = EntryBody::parse("- [ ] an ordinary checklist\n").unwrap();
        assert_eq!(body.kind(), TextEntry::NAME);
        assert_eq!(body.as_json(), "- [ ] an ordinary checklist\n");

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
        assert!(PlanEntry::encode(&duplicate).is_err());
    }
}
