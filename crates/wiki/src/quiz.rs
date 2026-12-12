//! A quiz, in the shape MedQuiz keeps its questions in.
//!
//! A quiz cell holds one question. The question is stored as it is in
//! MedQuiz's `quiz` collection, so a question can be copied over unchanged,
//! and its practice records are written back in the same shape. The types
//! and the field names follow that collection:
//!
//! - `A1`, `A2`: one answer among the options;
//! - `A3`: a main statement with sub-questions, each one single-answer;
//! - `X`: several answers among the options;
//! - `B`: several statements matched against one shared set of options.

use serde::{Deserialize, Serialize};

use crate::storage::error::Result;

/// One answer option. `oid` is the option's letter (`A`…`E`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct QuizOption {
    pub oid: String,
    #[serde(default)]
    pub text: String,
}

/// The commentary that comes with a question.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct QuizAnalysis {
    #[serde(default)]
    pub point: Option<String>,
    #[serde(default)]
    pub discuss: Option<String>,
    #[serde(default, rename = "ai_analysis")]
    pub ai_analysis: Option<String>,
    /// References, as URLs or as whatever the source recorded.
    #[serde(default)]
    pub link: Vec<String>,
}

/// A sub-question of an `A3`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SubQuiz {
    pub sub_quiz_id: i64,
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub options: Vec<QuizOption>,
    #[serde(default)]
    pub answer: String,
}

/// One statement of a `B`, with the option it matches.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MatchQuestion {
    pub question_id: i64,
    #[serde(default)]
    pub question_text: String,
    #[serde(default)]
    pub answer: String,
}

/// What every question carries besides its text, as MedQuiz records it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Origin {
    /// The question's id, as MedQuiz knows it.
    #[serde(rename = "_id", default)]
    pub id: String,
    #[serde(default)]
    pub class: Option<String>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub analysis: QuizAnalysis,
}

/// A question, by type. The tag is the uppercase `type` of the collection.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type")]
pub enum Quiz {
    #[serde(rename = "A1")]
    A1 {
        #[serde(flatten)]
        origin: Origin,
        #[serde(default)]
        question: String,
        #[serde(default)]
        options: Vec<QuizOption>,
        #[serde(default)]
        answer: String,
    },
    #[serde(rename = "A2")]
    A2 {
        #[serde(flatten)]
        origin: Origin,
        #[serde(default)]
        question: String,
        #[serde(default)]
        options: Vec<QuizOption>,
        #[serde(default)]
        answer: String,
    },
    #[serde(rename = "A3")]
    A3 {
        #[serde(flatten)]
        origin: Origin,
        #[serde(rename = "mainQuestion", default)]
        main_question: String,
        #[serde(rename = "subQuizs", default)]
        sub_quizzes: Vec<SubQuiz>,
    },
    #[serde(rename = "X")]
    X {
        #[serde(flatten)]
        origin: Origin,
        #[serde(default)]
        question: String,
        #[serde(default)]
        options: Vec<QuizOption>,
        #[serde(default)]
        answer: Vec<String>,
    },
    #[serde(rename = "B")]
    B {
        #[serde(flatten)]
        origin: Origin,
        #[serde(default)]
        questions: Vec<MatchQuestion>,
        #[serde(default)]
        options: Vec<QuizOption>,
    },
}

impl Quiz {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::A1 { .. } => "A1",
            Self::A2 { .. } => "A2",
            Self::A3 { .. } => "A3",
            Self::X { .. } => "X",
            Self::B { .. } => "B",
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::A1 { origin, .. }
            | Self::A2 { origin, .. }
            | Self::A3 { origin, .. }
            | Self::X { origin, .. }
            | Self::B { origin, .. } => &origin.id,
        }
    }

    /// The question cannot be used without an id: practice records are kept
    /// against it, and a record for an unknown question is lost.
    pub fn validate(&self) -> Result<()> {
        let empty = || {
            crate::storage::error::Error::Unknown("a quiz needs the id MedQuiz knows it by".into())
        };
        if self.id().trim().is_empty() {
            return Err(empty());
        }
        Ok(())
    }
}

/// Parse a question as MedQuiz stores it. Anything else is refused.
pub fn parse(content: &str) -> Result<Quiz> {
    let quiz: Quiz = serde_json::from_str(content)
        .map_err(|cause| crate::storage::error::Error::Unknown(format!("not a quiz: {cause}")))?;
    quiz.validate()?;
    Ok(quiz)
}

/// Parse a question from JSON that may be one question or a list of them.
/// A list yields every question it holds, so a paste of several questions
/// can be sorted into one cell each.
pub fn parse_many(value: &serde_json::Value) -> Result<Vec<Quiz>> {
    let items: Vec<&serde_json::Value> = match value {
        serde_json::Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    items
        .iter()
        .map(|item| {
            serde_json::to_string(item)
                .map_err(Into::into)
                .and_then(|text| parse(&text))
        })
        .collect()
}

/// The text of an option with its leading letter dropped: `A. Text` is `Text`.
pub fn option_text(text: &str) -> &str {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_uppercase() && bytes[1] == b'.' {
        text[2..].trim_start()
    } else {
        text
    }
}

/// The options as a Markdown list, one line per option.
fn option_lines(out: &mut String, options: &[QuizOption]) {
    for option in options {
        out.push_str("- **");
        out.push_str(&option.oid);
        out.push_str(".** ");
        out.push_str(&option.text);
        out.push('\n');
    }
}

fn analysis_section(out: &mut String, analysis: &QuizAnalysis) {
    if let Some(point) = analysis
        .point
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        out.push_str("\n**要点**\n\n");
        out.push_str(point);
        out.push('\n');
    }
    if let Some(discuss) = analysis
        .discuss
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        out.push_str("\n**解析**\n\n");
        out.push_str(discuss);
        out.push('\n');
    }
    if let Some(ai) = analysis
        .ai_analysis
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        out.push_str("\n**AI 分析**\n\n");
        out.push_str(ai);
        out.push('\n');
    }
    for link in &analysis.link {
        out.push_str("\n<");
        out.push_str(link);
        out.push_str(">\n");
    }
}

/// A single-answer question, `A1` and `A2`: the same text, and the two differ
/// only in how hard the answer is to tell apart.
fn single_answer(
    out: &mut String,
    kind: &str,
    question: &str,
    options: &[QuizOption],
    answer: &str,
    analysis: &QuizAnalysis,
) {
    let _ = kind;
    out.push_str(question.trim());
    out.push_str("\n\n");
    option_lines(out, options);
    out.push_str("\n**答案：");
    out.push_str(answer);
    out.push_str("**\n");
    analysis_section(out, analysis);
}

/// The question as Markdown: what the entry's body shows for it, and what
/// search and the agent tools read. The answer and the commentary are part
/// of it: in a wiki, a question is only as useful as what it teaches.
pub fn markdown(quiz: &Quiz) -> String {
    let mut out = String::new();
    match quiz {
        Quiz::A1 {
            question,
            options,
            answer,
            origin,
            ..
        }
        | Quiz::A2 {
            question,
            options,
            answer,
            origin,
            ..
        } => {
            single_answer(
                &mut out,
                quiz.kind(),
                question,
                options,
                answer,
                &origin.analysis,
            );
        }
        Quiz::X {
            question,
            options,
            answer,
            origin,
            ..
        } => {
            out.push_str(question.trim());
            out.push_str("\n\n");
            option_lines(&mut out, options);
            out.push_str("\n**答案：");
            out.push_str(&answer.join("、"));
            out.push_str("**\n");
            analysis_section(&mut out, &origin.analysis);
        }
        Quiz::A3 {
            main_question,
            sub_quizzes,
            origin,
            ..
        } => {
            out.push_str(main_question.trim());
            out.push('\n');
            for sub in sub_quizzes {
                out.push_str("\n**");
                out.push_str(&sub.sub_quiz_id.to_string());
                out.push_str(". ");
                out.push_str(sub.question.trim());
                out.push_str("**\n\n");
                option_lines(&mut out, &sub.options);
            }
            out.push_str("\n**答案：** ");
            let answers: Vec<String> = sub_quizzes
                .iter()
                .map(|sub| format!("{} {}", sub.sub_quiz_id, sub.answer))
                .collect();
            out.push_str(&answers.join("、"));
            out.push('\n');
            analysis_section(&mut out, &origin.analysis);
        }
        Quiz::B {
            questions,
            options,
            origin,
            ..
        } => {
            out.push_str("将以下陈述与选项对应：\n\n");
            for question in questions {
                out.push_str("- **");
                out.push_str(&question.question_id.to_string());
                out.push_str(".** ");
                out.push_str(question.question_text.trim());
                out.push('\n');
            }
            out.push('\n');
            option_lines(&mut out, options);
            out.push_str("\n**答案：** ");
            let answers: Vec<String> = questions
                .iter()
                .map(|question| format!("{} {}", question.question_id, question.answer))
                .collect();
            out.push_str(&answers.join("、"));
            out.push('\n');
            analysis_section(&mut out, &origin.analysis);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SINGLE: &str = r#"{
        "_id": "665f0c1a2b3c4d5e6f70819a", "type": "A1", "class": "内科", "unit": "消化系统",
        "tags": ["胃溃疡"], "question": "胃溃疡最常见的并发症是？",
        "options": [{"oid": "A", "text": "A. 出血"}, {"oid": "B", "text": "B. 穿孔"}, {"oid": "C", "text": "C. 幽门梗阻"}],
        "answer": "A", "analysis": {"point": "出血占首位", "discuss": "约20%的患者", "link": ["https://example.org/ref"]},
        "source": "真题", "surrealRecordId": {"Something": "the collection adds this and it is not ours"}
    }"#;

    #[test]
    fn a_question_round_trips_and_keeps_the_fields_medquiz_uses() {
        let quiz = parse(SINGLE).unwrap();
        let Quiz::A1 {
            answer,
            options,
            origin,
            ..
        } = &quiz
        else {
            panic!("expected an A1 question");
        };
        assert_eq!(origin.id, "665f0c1a2b3c4d5e6f70819a");
        assert_eq!(answer, "A");
        assert_eq!(options[2].oid, "C");
        assert_eq!(
            origin.analysis.link,
            vec!["https://example.org/ref".to_string()]
        );
        // Stored again, it is the same JSON shape: `type` is the tag.
        let again = serde_json::to_value(&quiz).unwrap();
        assert_eq!(again["type"], "A1");
        assert_eq!(again["_id"], "665f0c1a2b3c4d5e6f70819a");
        assert_eq!(parse(&again.to_string()).unwrap(), quiz);
    }

    #[test]
    fn every_type_parses_and_renders_its_answer() {
        let base = json!({"_id": "q1", "class": "外科", "analysis": {"discuss": "解析一"}});
        let a3 = json!({
            "_id": "q1", "type": "A3", "mainQuestion": "关于休克：",
            "subQuizs": [
                {"subQuizId": 1, "question": "失血量?", "options": [{"oid": "A", "text": "A. 800ml"}, {"oid": "B", "text": "B. 1500ml"}], "answer": "B"},
                {"subQuizId": 2, "question": "首选?", "options": [{"oid": "A", "text": "A. 输血"}, {"oid": "B", "text": "B. 补液"}], "answer": "A"}
            ]
        });
        let b = json!({
            "_id": "q2", "type": "B",
            "questions": [{"questionId": 1, "questionText": "疝内容物", "answer": "A"}, {"questionId": 2, "questionText": "疝外被盖", "answer": "B"}],
            "options": [{"oid": "A", "text": "A. 肠管"}, {"oid": "B", "text": "B. 皮肤"}]
        });
        let x = json!({"_id": "q3", "type": "X", "question": "哪些是感染性疾病？", "options": [{"oid": "A", "text": "A. 结核"}, {"oid": "B", "text": "B. 骨折"}, {"oid": "C", "text": "C. 肝炎"}], "answer": ["A", "C"]});
        assert_eq!(x["type"], "X");
        let a3 = parse(&a3.to_string()).unwrap();
        let Quiz::A3 { sub_quizzes, .. } = &a3 else {
            panic!("A3")
        };
        assert_eq!(sub_quizzes[1].sub_quiz_id, 2);
        let text = markdown(&a3);
        assert!(text.starts_with("关于休克："), "{text}");
        assert!(
            text.contains("**1. 失血量?**") && text.contains("**答案：** 1 B、2 A"),
            "{text}"
        );
        let text = markdown(&parse(&b.to_string()).unwrap());
        assert!(
            text.contains("1.** 疝内容物") && text.contains("**答案：** 1 A、2 B"),
            "{text}"
        );
        let text = markdown(&parse(&x.to_string()).unwrap());
        assert!(text.contains("**答案：A、C**"), "{text}");
        let a2 = json!({"_id": "q4", "type": "A2", "question": "题干", "options": [{"oid": "E", "text": "E. 选项"}], "answer": "E"});
        let text = markdown(&parse(&a2.to_string()).unwrap());
        assert!(
            text.contains("- **E.** E. 选项") && text.contains("**答案：E**"),
            "{text}"
        );
        let _ = base;
    }

    #[test]
    fn what_is_not_a_question_is_refused_and_a_list_yields_each() {
        assert!(parse("just text").is_err());
        assert!(
            parse(r#"{"type": "A1", "question": "no id", "answer": "A"}"#).is_err(),
            "a question without its id is refused"
        );
        assert!(
            parse(r#"{"_id": "q", "type": "Z"}"#).is_err(),
            "an unknown type is refused"
        );
        let pasted = json!([
            {"_id": "q1", "type": "A1", "question": "一", "options": [], "answer": "A"},
            {"_id": "q2", "type": "X", "question": "二", "options": [], "answer": ["A"]}
        ]);
        let quizzes = parse_many(&pasted).unwrap();
        assert_eq!(
            quizzes.iter().map(Quiz::id).collect::<Vec<_>>(),
            vec!["q1", "q2"]
        );
        assert_eq!(parse_many(&pasted[0]).unwrap().len(), 1);
    }

    #[test]
    fn an_option_letter_is_dropped_only_when_it_leads() {
        assert_eq!(option_text("A. 出血"), "出血");
        assert_eq!(option_text("B.穿孔"), "穿孔");
        assert_eq!(option_text("AB. 不是选项字母"), "AB. 不是选项字母");
        assert_eq!(option_text("单纯文本"), "单纯文本");
    }
}
