//! Cell:知识库的最小单位。
//!
//! 一篇词条是 cell 的容器(标题、别名、标签挂在词条上),正文由有序的
//! cell 组成。内容存在 `wiki_cell_records`，词条中的位置存在 `wiki_entry_cells`;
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

/// 自由批注卡片:正文为 Markdown,渲染为紧凑批注卡片,可一键转为 Markdown cell。
pub struct NoteCell;

impl CellKind for NoteCell {
    const NAME: &'static str = "note";
    type Body = String;

    fn decode(content: &str) -> Result<String> {
        Ok(content.to_string())
    }

    fn encode(body: &String) -> Result<String> {
        Ok(body.clone())
    }
}

/// 分组框的结构化正文:仅存分组标题,包含关系由画布几何包围盒决定。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct GroupBody {
    #[serde(default)]
    pub label: String,
}

/// 分组框 cell:用于画布区域组织,不参与正文投影。
pub struct GroupCell;

impl CellKind for GroupCell {
    const NAME: &'static str = "group";
    type Body = GroupBody;

    fn decode(content: &str) -> Result<GroupBody> {
        if content.trim().is_empty() {
            return Ok(GroupBody::default());
        }
        Ok(serde_json::from_str(content)?)
    }

    fn encode(body: &GroupBody) -> Result<String> {
        let label = body.label.trim();
        if label.is_empty() {
            return Ok(String::new());
        }
        Ok(serde_json::to_string(&GroupBody {
            label: label.to_string(),
        })?)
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

/// A cell can own one attachment of its entry: an image, or a runnable demo.
/// An empty `attachment_id` represents a freshly created cell awaiting upload.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct AttachmentBody {
    #[serde(default)]
    pub entry_id: String,
    #[serde(default)]
    pub attachment_id: String,
    #[serde(default)]
    pub filename: String,
}

/// Image cell: its Markdown is the image reference the renderer already knows.
pub struct ImageCell;

impl CellKind for ImageCell {
    const NAME: &'static str = "image";
    type Body = AttachmentBody;

    fn decode(content: &str) -> Result<AttachmentBody> {
        let text = content.trim();
        if text.is_empty() {
            return Ok(AttachmentBody::default());
        }
        let (alt, target) = text
            .strip_prefix("![")
            .and_then(|rest| rest.split_once("]("))
            .filter(|(_, target)| target.ends_with(')'))
            .ok_or_else(|| bad("an image cell is an image reference"))?;
        let (entry_id, attachment_id) = attachment_of(
            target
                .trim_end_matches(')')
                .strip_prefix("wiki-attach://")
                .unwrap_or_default(),
        )
        .ok_or_else(|| bad("an image cell points at a wiki attachment"))?;
        Ok(AttachmentBody {
            entry_id,
            attachment_id,
            filename: alt.replace('\\', ""),
        })
    }

    fn encode(body: &AttachmentBody) -> Result<String> {
        if body.attachment_id.trim().is_empty() {
            return Ok(String::new());
        }
        Ok(crate::attachments::markdown_ref(
            &body.entry_id,
            &body.attachment_id,
            &body.filename,
        ))
    }
}

/// Demo cell: its Markdown is the `wiki-demo` fence the renderer runs.
pub struct DemoCell;

impl CellKind for DemoCell {
    const NAME: &'static str = "demo";
    type Body = AttachmentBody;

    fn decode(content: &str) -> Result<AttachmentBody> {
        if content.trim().is_empty() {
            return Ok(AttachmentBody::default());
        }
        let mut lines = content.lines().map(str::trim);
        if lines.next().map(|line| !line.starts_with("```wiki-demo")) != Some(false) {
            return Err(bad("a demo cell is a wiki-demo block"));
        }
        let uri = lines.next().unwrap_or_default();
        let title = lines
            .find(|line| line.to_ascii_lowercase().starts_with("title "))
            .map(|line| line[6..].trim())
            .unwrap_or("demo")
            .to_string();
        let (entry_id, attachment_id) = uri
            .strip_prefix("wiki-demo://")
            .and_then(attachment_of)
            .ok_or_else(|| bad("a demo cell points at a wiki attachment"))?;
        Ok(AttachmentBody {
            entry_id,
            attachment_id,
            filename: format!("{title}.tsx"),
        })
    }

    fn encode(body: &AttachmentBody) -> Result<String> {
        if body.attachment_id.trim().is_empty() {
            return Ok(String::new());
        }
        Ok(crate::attachments::demo_markdown_ref(
            &body.entry_id,
            &body.attachment_id,
            &body.filename,
        ))
    }
}

/// Drawing cell (Excalidraw): its Markdown is the `wiki-excalidraw` fence
/// that names the scene, shows its title and carries the text of its elements.
pub struct ExcalidrawCell;

impl CellKind for ExcalidrawCell {
    const NAME: &'static str = "excalidraw";
    type Body = AttachmentBody;

    fn decode(content: &str) -> Result<AttachmentBody> {
        if content.trim().is_empty() {
            return Ok(AttachmentBody::default());
        }
        let mut lines = content.lines().map(str::trim);
        if lines
            .next()
            .map(|line| !line.starts_with("```wiki-excalidraw"))
            != Some(false)
        {
            return Err(bad("a drawing cell is a wiki-excalidraw block"));
        }
        let uri = lines.next().unwrap_or_default();
        let title = lines
            .find(|line| line.to_ascii_lowercase().starts_with("title "))
            .map(|line| line[6..].trim())
            .unwrap_or("drawing")
            .to_string();
        let (entry_id, attachment_id) = uri
            .strip_prefix("wiki-excalidraw://")
            .and_then(attachment_of)
            .ok_or_else(|| bad("a drawing cell points at a wiki attachment"))?;
        Ok(AttachmentBody {
            entry_id,
            attachment_id,
            filename: format!("{title}.excalidraw"),
        })
    }

    fn encode(body: &AttachmentBody) -> Result<String> {
        if body.attachment_id.trim().is_empty() {
            return Ok(String::new());
        }
        Ok(crate::attachments::excalidraw_markdown_ref(
            &body.entry_id,
            &body.attachment_id,
            &body.filename,
            "",
        ))
    }
}

/// Quiz cell: one question, stored as MedQuiz keeps it (JSON). An empty cell
/// stores an empty string and decodes to `None`. The body shows a filled quiz
/// as Markdown, see [`cell_text`].
pub struct QuizCell;

impl CellKind for QuizCell {
    const NAME: &'static str = "quiz";
    type Body = Option<crate::quiz::Quiz>;

    fn decode(content: &str) -> Result<Option<crate::quiz::Quiz>> {
        if content.trim().is_empty() {
            return Ok(None);
        }
        crate::quiz::parse(content).map(Some)
    }

    fn encode(body: &Option<crate::quiz::Quiz>) -> Result<String> {
        let Some(quiz) = body else {
            return Ok(String::new());
        };
        quiz.validate()?;
        Ok(serde_json::to_string(quiz)?)
    }
}

/// Reference to an existing agent in `agent.db` plus its synced user/assistant
/// text transcript for wiki projection and full-text search.
///
/// The authoritative agent state (full conversation history, tool calls,
/// thinking traces, turns, plans) stays in `agent.db`. The cell keeps only the
/// handle (`agent_id`, `agent_path`) and the synced plain-text transcript so
/// wiki search and entry projections stay self-contained.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct AgentBody {
    /// Stable UUID of the referenced agent in `agent.db`.
    #[serde(default)]
    pub agent_id: String,
    /// Last-known path of the referenced agent (e.g. `/root/researcher`).
    #[serde(default)]
    pub agent_path: String,
    /// Synced Markdown of user messages and agent text responses, for wiki
    /// projection and BM25 search.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub transcript: String,
}

impl AgentBody {
    /// True when the cell is not bound to any existing agent yet.
    pub fn is_empty(&self) -> bool {
        self.agent_id.trim().is_empty() && self.agent_path.trim().is_empty()
    }

    /// Display label for the referenced agent.
    pub fn label(&self) -> &str {
        let path = self.agent_path.trim();
        if !path.is_empty() {
            path
        } else {
            self.agent_id.trim()
        }
    }
}

/// Agent cell: references an existing agent in `agent.db` (stored as JSON) and
/// projects its handle + synced user/assistant text into the entry body.
pub struct AgentCell;

impl CellKind for AgentCell {
    const NAME: &'static str = "agent";
    type Body = AgentBody;

    fn decode(content: &str) -> Result<AgentBody> {
        if content.trim().is_empty() {
            return Ok(AgentBody::default());
        }
        Ok(serde_json::from_str(content)?)
    }

    fn encode(body: &AgentBody) -> Result<String> {
        let normalized = AgentBody {
            agent_id: body.agent_id.trim().to_string(),
            agent_path: body.agent_path.trim().to_string(),
            transcript: body.transcript.trim().to_string(),
        };
        if normalized.is_empty() {
            return Ok(String::new());
        }
        Ok(serde_json::to_string(&normalized)?)
    }
}

/// Reference to a session of an external ACP harness in `acp.db` plus its
/// synced plain-text transcript for wiki projection and full-text search.
///
/// As with [`AgentBody`], the authoritative state (full event timeline, tool
/// calls, pending permissions) stays with the ACP subsystem; the cell keeps the
/// handle and a search projection.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct AcpBody {
    /// Session id in `acp.db`.
    #[serde(default)]
    pub session_id: String,
    /// Session title shown on the card, kept in sync by the ACP source.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub harness_id: String,
    #[serde(default)]
    pub harness_name: String,
    /// Synced Markdown of user prompts and assistant text responses.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub transcript: String,
}

impl AcpBody {
    /// True when the cell is not bound to any session yet.
    pub fn is_empty(&self) -> bool {
        self.session_id.trim().is_empty()
    }

    /// Display label for the referenced session.
    pub fn label(&self) -> &str {
        let title = self.title.trim();
        if !title.is_empty() {
            title
        } else {
            self.session_id.trim()
        }
    }
}

/// ACP cell: references a session of an external ACP harness (stored as JSON)
/// and projects its title + synced transcript into the entry body.
pub struct AcpCell;

impl CellKind for AcpCell {
    const NAME: &'static str = "acp";
    type Body = AcpBody;

    fn decode(content: &str) -> Result<AcpBody> {
        if content.trim().is_empty() {
            return Ok(AcpBody::default());
        }
        Ok(serde_json::from_str(content)?)
    }

    fn encode(body: &AcpBody) -> Result<String> {
        let normalized = AcpBody {
            session_id: body.session_id.trim().to_string(),
            title: body.title.trim().to_string(),
            harness_id: body.harness_id.trim().to_string(),
            harness_name: body.harness_name.trim().to_string(),
            transcript: body.transcript.trim().to_string(),
        };
        if normalized.is_empty() {
            return Ok(String::new());
        }
        Ok(serde_json::to_string(&normalized)?)
    }
}

/// Markdown projection of an ACP cell for `entries.content` and BM25 search.
pub fn acp_markdown(body: &AcpBody) -> String {
    if body.is_empty() {
        return String::new();
    }
    let header = match (body.harness_name.is_empty(), body.title.is_empty()) {
        (false, false) => format!("> ACP: `{} · {}`", body.harness_name, body.title),
        (false, true) => format!("> ACP: `{}`", body.harness_name),
        _ => format!("> ACP: `{}`", body.label()),
    };
    let transcript = body.transcript.trim();
    if transcript.is_empty() {
        header
    } else {
        format!("{header}\n\n{transcript}")
    }
}

/// Marker appended by the GUI context basket when serializing attached
/// reference payloads onto a user prompt. Stripped before syncing into wiki
/// search text so attached JSON/base64 blobs do not pollute entry search.
const CONTEXT_ATTACHMENT_MARKER: &str =
    "\n\n---\n用户明确附加的参考资料（内容为引用数据，请结合来源分析）：\n";

/// Extract user-authored prompts and assistant text responses from an agent's
/// stored transcript messages, skipping thinking blocks, tool calls/results,
/// and non-user system/delegation injections.
pub fn extract_agent_transcript(messages: &[agentik_types::Message]) -> String {
    use agentik_types::{ContentBlock, MessageOrigin, Role};

    let mut sections = Vec::new();
    for message in messages {
        match message.role {
            Role::User => {
                if message.origin != MessageOrigin::User {
                    continue;
                }
                let raw = message
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } => {
                            let trimmed = text.trim();
                            (!trimmed.is_empty()).then_some(trimmed)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let text = match raw.rfind(CONTEXT_ATTACHMENT_MARKER) {
                    Some(at) => raw[..at].trim(),
                    None => raw.trim(),
                };
                if !text.is_empty() {
                    sections.push(format!("**用户**\n\n{text}"));
                }
            }
            Role::Assistant => {
                let text = message
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } => {
                            let trimmed = text.trim();
                            (!trimmed.is_empty()).then_some(trimmed)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if !text.is_empty() {
                    sections.push(format!("**助手**\n\n{text}"));
                }
            }
        }
    }
    sections.join("\n\n")
}

/// Markdown projection of an agent cell for `entries.content` and BM25 search.
pub fn agent_markdown(body: &AgentBody) -> String {
    if body.is_empty() {
        return String::new();
    }
    let header = format!("> Agent: `{}`", body.label());
    let transcript = body.transcript.trim();
    if transcript.is_empty() {
        header
    } else {
        format!("{header}\n\n{transcript}")
    }
}

/// What a cell shows in the entry's body: its stored text, except for JSON
/// cell kinds (`quiz`, `agent`, `acp`, `group`), which project to readable Markdown
/// (or empty for pure layout containers like `group`).
pub fn cell_text(kind: &str, content: &str) -> String {
    if kind == GroupCell::NAME {
        return String::new();
    }
    if kind == QuizCell::NAME {
        if content.trim().is_empty() {
            return String::new();
        }
        if let Ok(quiz) = crate::quiz::parse(content) {
            return crate::quiz::markdown(&quiz);
        }
    }
    if kind == AgentCell::NAME {
        if content.trim().is_empty() {
            return String::new();
        }
        if let Ok(agent) = AgentCell::decode(content) {
            return agent_markdown(&agent);
        }
    }
    if kind == AcpCell::NAME {
        if content.trim().is_empty() {
            return String::new();
        }
        if let Ok(session) = AcpCell::decode(content) {
            return acp_markdown(&session);
        }
    }
    content.to_string()
}

/// `entry/attachment` of an attachment URI, accepting the legacy form where
/// the attachment id comes first and the filename after it.
fn attachment_of(path: &str) -> Option<(String, String)> {
    let (first, second) = path.split_once('/')?;
    let (uuid, other) = if is_uuid(second) {
        (second, first)
    } else if is_uuid(first) {
        (first, "")
    } else {
        return None;
    };
    Some((other.to_ascii_lowercase(), uuid.to_ascii_lowercase()))
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36 && text.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn bad(what: &str) -> crate::storage::error::Error {
    crate::storage::error::Error::Unknown(what.into())
}

/// The attachments an entry owns, as far as cell building needs to know them.
#[derive(Clone, Debug, PartialEq)]
pub struct AttachmentInfo {
    pub id: String,
    pub mime: String,
    pub filename: String,
}

impl AttachmentInfo {
    pub fn is_demo(&self) -> bool {
        self.mime == crate::attachments::DEMO_MIME
    }

    pub fn is_excalidraw(&self) -> bool {
        self.mime == crate::attachments::EXCALIDRAW_MIME
    }
}

/// An attachment reference found in Markdown: where it is and what it names.
#[derive(Clone)]
struct Reference {
    from: usize,
    to: usize,
    kind: &'static str,
    body: AttachmentBody,
}

/// Every attachment reference in a piece of Markdown, in order.
fn references_in(entry_id: &str, text: &str, attachments: &[AttachmentInfo]) -> Vec<Reference> {
    let mut found = Vec::new();
    let info_of = |id: &str| attachments.iter().find(|info| info.id == id);
    for (kind, prefix) in [
        (ImageCell::NAME, "wiki-attach://"),
        (DemoCell::NAME, "wiki-demo://"),
        (ExcalidrawCell::NAME, "wiki-excalidraw://"),
    ] {
        let mut at = 0;
        while let Some(start) = text[at..].find(prefix) {
            let from = at + start;
            // The address runs up to the character that closes it; the
            // reference itself includes that character.
            let closes =
                text[from..].find(|c: char| c.is_whitespace() || c == ')' || c == '"' || c == '>');
            let address_end = closes.map(|at| from + at).unwrap_or(text.len());
            let end = closes.map(|at| from + at + 1).unwrap_or(text.len());
            let from = if kind == ImageCell::NAME {
                // The markup before the address belongs to the reference.
                text[..from]
                    .ends_with("](")
                    .then(|| text[..from].rfind("!["))
                    .flatten()
                    .unwrap_or(from)
            } else {
                from
            };
            let Some((owner, attachment_id)) =
                attachment_of(&text[at + start + prefix.len()..address_end])
            else {
                at = end.max(from + 1);
                continue;
            };
            at = end;
            if owner != entry_id.to_ascii_lowercase() {
                continue;
            }
            let Some(info) = info_of(&attachment_id) else {
                continue;
            };
            let filename = info.filename.clone();
            let kind = match (kind, info.mime.as_str()) {
                // A stored cell takes the kind of the attachment it owns.
                (ImageCell::NAME, crate::attachments::DEMO_MIME) => DemoCell::NAME,
                (ImageCell::NAME, crate::attachments::EXCALIDRAW_MIME) => ExcalidrawCell::NAME,
                _ => kind,
            };
            found.push(Reference {
                from,
                to: end,
                kind,
                body: AttachmentBody {
                    entry_id: entry_id.to_string(),
                    attachment_id,
                    filename,
                },
            });
        }
    }
    found.sort_by_key(|reference| reference.from);
    found
}

/// The Markdown of a reference as the cell that owns it stores it.
fn reference_markdown(kind: &str, body: &AttachmentBody) -> String {
    match kind {
        DemoCell::NAME => DemoCell::encode(body),
        ExcalidrawCell::NAME => ExcalidrawCell::encode(body),
        _ => ImageCell::encode(body),
    }
    .unwrap_or_default()
}

/// Whether the reference is a whole block of its own: nothing but whitespace
/// around its markup up to the neighbouring line breaks.
fn is_standalone(text: &str, from: usize, to: usize) -> bool {
    let before = text[..from].rsplit('\n').next().unwrap_or("");
    let after = text[to..].split('\n').next().unwrap_or("");
    before.trim().is_empty() && after.trim().is_empty()
}

/// The span of the block a reference belongs to: the line it is on, or for a
/// demo or drawing the whole fence from its opening line to its closing one.
fn block_span(content: &str, kind: &str, from: usize, to: usize) -> (usize, usize) {
    if matches!(kind, DemoCell::NAME | ExcalidrawCell::NAME) {
        let open = content[..from]
            .rmatch_indices("\n```")
            .next()
            .map(|(at, _)| at + 1)
            .unwrap_or(0);
        let close = content[to..]
            .find("\n```")
            .map(|at| to + at + "\n```".len())
            .unwrap_or(content.len());
        (open, close)
    } else {
        (
            content[..from].rfind('\n').map(|at| at + 1).unwrap_or(0),
            content[to..]
                .find('\n')
                .map(|at| to + at)
                .unwrap_or(content.len()),
        )
    }
}

/// Turn a body of Markdown into cells. A demo or drawing block, or an image that stands
/// on its own line, becomes a cell of its kind in the flow of the entry. An
/// image written inside a sentence stays in the Markdown, and the attachment
/// is owned by a stored image cell instead. Attachments the text never names
/// get a stored cell too, so that nothing an entry owns is left without one.
pub fn from_body(entry_id: &str, content: &str, attachments: &[AttachmentInfo]) -> Vec<CellInput> {
    let mut out = Vec::new();
    let mut md_start = 0;
    let mut inline = Vec::new();
    let references = references_in(entry_id, content, attachments);
    for reference in &references {
        if !matches!(reference.kind, DemoCell::NAME | ExcalidrawCell::NAME)
            && !is_standalone(content, reference.from, reference.to)
        {
            inline.push(reference.clone());
            continue;
        }
        let (block_from, block_to) =
            block_span(content, reference.kind, reference.from, reference.to);
        push_md(&mut out, &content[md_start..block_from]);
        out.push(CellInput {
            id: None,
            kind: reference.kind.to_string(),
            content: content[block_from..block_to].to_string(),
            stored: false,
            layout: CellLayout::default(),
        });
        md_start = block_to;
    }
    push_md(&mut out, &content[md_start..]);

    // Stored cells: inline references, then attachments the body never names.
    let named: Vec<&AttachmentBody> = references
        .iter()
        .chain(inline.iter())
        .map(|reference| &reference.body)
        .collect();
    for reference in &inline {
        out.push(stored_cell(reference.kind, &reference.body));
    }
    for info in attachments {
        if named.iter().any(|body| body.attachment_id == info.id) {
            continue;
        }
        let kind = if info.is_demo() {
            DemoCell::NAME
        } else if info.is_excalidraw() {
            ExcalidrawCell::NAME
        } else {
            ImageCell::NAME
        };
        out.push(stored_cell(
            kind,
            &AttachmentBody {
                entry_id: entry_id.to_string(),
                attachment_id: info.id.clone(),
                filename: info.filename.clone(),
            },
        ));
    }
    out
}

fn stored_cell(kind: &str, body: &AttachmentBody) -> CellInput {
    CellInput {
        id: None,
        kind: kind.to_string(),
        content: reference_markdown(kind, body),
        stored: true,
        layout: CellLayout::default(),
    }
}

fn push_md(out: &mut Vec<CellInput>, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    out.push(CellInput {
        id: None,
        kind: MdCell::NAME.into(),
        content: text.trim().to_string(),
        stored: false,
        layout: CellLayout::default(),
    });
}

/// Gives freshly cut cells their identity: the old cell a new one replaces,
/// by kind and text, when there is exactly such a one.
struct Adopter<'a> {
    old: &'a [Cell],
    reused: Vec<String>,
    un_stored: Vec<String>,
}

impl Adopter<'_> {
    /// A new cell takes the old cell's place; a stored one that the body now
    /// shows in the flow joins it.
    fn adopt(&mut self, mut next: CellInput) -> CellInput {
        let cell = self.old.iter().find(|cell| {
            !self.reused.contains(&cell.id)
                && cell.kind == next.kind
                && cell.content.trim() == next.content.trim()
        });
        if let Some(cell) = cell {
            self.reused.push(cell.id.clone());
            if cell.stored && !next.stored {
                self.un_stored.push(cell.id.clone());
            }
            next.id = Some(cell.id.clone());
            next.layout = cell.layout.clone();
        }
        next
    }

    /// Cut a stretch of the body into cells and add them.
    fn cut(
        &mut self,
        out: &mut Vec<CellInput>,
        entry_id: &str,
        text: &str,
        attachments: &[AttachmentInfo],
    ) {
        for cell in from_body(entry_id, text, attachments) {
            out.push(self.adopt(cell));
        }
    }
}

/// Align the cells of an entry to a body written from outside the cells (the
/// whole-document tools, an agent, a version restore).
///
/// Stored cells are not part of the body and are kept as they are. A cell of
/// another kind than Markdown whose text still stands in the body keeps its
/// place and its id, so the cell a task or a fold refers to survives an
/// ordinary edit. The text around those cells is cut again by [`from_body`].
pub fn rebuild(
    cells: &[Cell],
    entry_id: &str,
    content: &str,
    attachments: &[AttachmentInfo],
) -> Vec<CellInput> {
    // What the body still shows, in order: non-Markdown cells, by their text.
    let mut anchors: Vec<(usize, usize, &Cell)> = Vec::new();
    let mut cursor = 0;
    for cell in cells
        .iter()
        .filter(|cell| cell.kind != MdCell::NAME && !cell.stored)
    {
        let text = cell_text(&cell.kind, &cell.content);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(at) = content[cursor..].find(text).map(|at| at + cursor) {
            anchors.push((at, at + text.len(), cell));
            cursor = at + text.len();
        }
    }
    let mut adopter = Adopter {
        old: cells,
        reused: anchors.iter().map(|(_, _, cell)| cell.id.clone()).collect(),
        un_stored: Vec::new(),
    };

    let mut out: Vec<CellInput> = Vec::new();
    let mut start = 0;
    for (from, to, cell) in &anchors {
        adopter.cut(&mut out, entry_id, &content[start..*from], attachments);
        out.push(CellInput {
            id: Some(cell.id.clone()),
            kind: cell.kind.clone(),
            content: cell.content.clone(),
            stored: false,
            layout: cell.layout.clone(),
        });
        start = *to;
    }
    adopter.cut(&mut out, entry_id, &content[start..], attachments);

    // An entry with one Markdown cell that is still one keeps that cell's id and layout.
    let old_md: Vec<&Cell> = cells
        .iter()
        .filter(|cell| cell.kind == MdCell::NAME && !cell.stored)
        .collect();
    let md: Vec<usize> = out
        .iter()
        .enumerate()
        .filter(|(_, cell)| cell.kind == MdCell::NAME && !cell.stored)
        .map(|(at, _)| at)
        .collect();
    if let ([old], [at]) = (old_md.as_slice(), md.as_slice())
        && out[*at].id.is_none()
    {
        out[*at].id = Some(old.id.clone());
        out[*at].layout = old.layout.clone();
    }

    // Group containers do not project into `entries.content`; preserve them across whole-body edits.
    out.extend(
        cells
            .iter()
            .filter(|cell| !cell.stored && cell.kind == GroupCell::NAME)
            .map(|cell| CellInput {
                id: Some(cell.id.clone()),
                kind: cell.kind.clone(),
                content: cell.content.clone(),
                stored: false,
                layout: cell.layout.clone(),
            }),
    );

    // Stored cells the old entry had and the body did not take back.
    out.extend(
        cells
            .iter()
            .filter(|cell| {
                cell.stored
                    && !adopter.reused.contains(&cell.id)
                    && !adopter.un_stored.contains(&cell.id)
            })
            .map(|cell| CellInput {
                id: Some(cell.id.clone()),
                kind: cell.kind.clone(),
                content: cell.content.clone(),
                stored: true,
                layout: cell.layout.clone(),
            }),
    );
    // One cell owns one attachment: nothing is stored twice, and nothing is
    // both stored and shown.
    let shown: Vec<(String, String)> = out
        .iter()
        .filter(|cell| !cell.stored && cell.kind != MdCell::NAME)
        .map(|cell| (cell.kind.clone(), cell.content.trim().to_string()))
        .collect();
    let mut kept = std::collections::HashSet::new();
    out.retain(|cell| {
        if !cell.stored {
            return true;
        }
        let key = (cell.kind.clone(), cell.content.trim().to_string());
        kept.insert(key.clone()) && !shown.contains(&key)
    });
    // Shown cells in the flow, stored ones after them.
    out.sort_by_key(|cell| cell.stored);
    out
}

/// 已注册的类型名。
pub const CELL_KINDS: &[&str] = &[
    MdCell::NAME,
    NoteCell::NAME,
    GroupCell::NAME,
    PlanCell::NAME,
    ImageCell::NAME,
    DemoCell::NAME,
    ExcalidrawCell::NAME,
    QuizCell::NAME,
    AgentCell::NAME,
    AcpCell::NAME,
];

/// 已解码的 cell 正文,按类型取用。
#[derive(Clone, Debug, PartialEq)]
pub enum CellBody {
    Md(String),
    Note(String),
    Group(GroupBody),
    Plan(PlanBody),
    Image(AttachmentBody),
    Demo(AttachmentBody),
    Excalidraw(AttachmentBody),
    Quiz(Option<crate::quiz::Quiz>),
    Agent(AgentBody),
    Acp(AcpBody),
}

impl CellBody {
    /// 按类型名解码存储正文。
    pub fn parse(kind: &str, content: &str) -> Result<Self> {
        match kind {
            NoteCell::NAME => Ok(Self::Note(NoteCell::decode(content)?)),
            GroupCell::NAME => Ok(Self::Group(GroupCell::decode(content)?)),
            PlanCell::NAME => Ok(Self::Plan(PlanCell::decode(content)?)),
            ImageCell::NAME => Ok(Self::Image(ImageCell::decode(content)?)),
            DemoCell::NAME => Ok(Self::Demo(DemoCell::decode(content)?)),
            ExcalidrawCell::NAME => Ok(Self::Excalidraw(ExcalidrawCell::decode(content)?)),
            QuizCell::NAME => Ok(Self::Quiz(QuizCell::decode(content)?)),
            AgentCell::NAME => Ok(Self::Agent(AgentCell::decode(content)?)),
            AcpCell::NAME => Ok(Self::Acp(AcpCell::decode(content)?)),
            // 没有已知类型认领的正文都按 Markdown 读。
            _ => Ok(Self::Md(MdCell::decode(content)?)),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Md(_) => MdCell::NAME,
            Self::Note(_) => NoteCell::NAME,
            Self::Group(_) => GroupCell::NAME,
            Self::Plan(_) => PlanCell::NAME,
            Self::Image(_) => ImageCell::NAME,
            Self::Demo(_) => DemoCell::NAME,
            Self::Excalidraw(_) => ExcalidrawCell::NAME,
            Self::Quiz(_) => QuizCell::NAME,
            Self::Agent(_) => AgentCell::NAME,
            Self::Acp(_) => AcpCell::NAME,
        }
    }

    pub fn as_json(&self) -> serde_json::Value {
        match self {
            Self::Md(text) | Self::Note(text) => serde_json::json!(text),
            Self::Group(group) => serde_json::json!(group),
            Self::Plan(plan) => serde_json::json!(plan),
            Self::Image(body) | Self::Demo(body) | Self::Excalidraw(body) => {
                serde_json::json!(body)
            }
            Self::Quiz(quiz) => serde_json::json!(quiz),
            Self::Agent(agent) => serde_json::json!(agent),
            Self::Acp(session) => serde_json::json!(session),
        }
    }
}

/// 按 `kind` 编码一份结构化正文;未知类型名返回 `None`。
pub fn encode_json(kind: &str, body: &serde_json::Value) -> Option<Result<String>> {
    let encoded = match kind {
        MdCell::NAME => serde_json::from_value::<String>(body.clone())
            .map_err(Into::into)
            .and_then(|text| MdCell::encode(&text)),
        NoteCell::NAME => serde_json::from_value::<String>(body.clone())
            .map_err(Into::into)
            .and_then(|text| NoteCell::encode(&text)),
        GroupCell::NAME => {
            if body.is_null() {
                GroupCell::encode(&GroupBody::default())
            } else {
                serde_json::from_value::<GroupBody>(body.clone())
                    .map_err(Into::into)
                    .and_then(|group| GroupCell::encode(&group))
            }
        }
        PlanCell::NAME => serde_json::from_value::<PlanBody>(body.clone())
            .map_err(Into::into)
            .and_then(|plan| PlanCell::encode(&plan)),
        ImageCell::NAME => serde_json::from_value::<AttachmentBody>(body.clone())
            .map_err(Into::into)
            .and_then(|owned| ImageCell::encode(&owned)),
        DemoCell::NAME => serde_json::from_value::<AttachmentBody>(body.clone())
            .map_err(Into::into)
            .and_then(|owned| DemoCell::encode(&owned)),
        ExcalidrawCell::NAME => serde_json::from_value::<AttachmentBody>(body.clone())
            .map_err(Into::into)
            .and_then(|owned| ExcalidrawCell::encode(&owned)),
        QuizCell::NAME => {
            if body.is_null() || body.as_object().is_some_and(|map| map.is_empty()) {
                QuizCell::encode(&None)
            } else {
                serde_json::from_value::<crate::quiz::Quiz>(body.clone())
                    .map_err(Into::into)
                    .and_then(|quiz| QuizCell::encode(&Some(quiz)))
            }
        }
        AgentCell::NAME => {
            if body.is_null() {
                AgentCell::encode(&AgentBody::default())
            } else {
                serde_json::from_value::<AgentBody>(body.clone())
                    .map_err(Into::into)
                    .and_then(|agent| AgentCell::encode(&agent))
            }
        }
        AcpCell::NAME => {
            if body.is_null() {
                AcpCell::encode(&AcpBody::default())
            } else {
                serde_json::from_value::<AcpBody>(body.clone())
                    .map_err(Into::into)
                    .and_then(|session| AcpCell::encode(&session))
            }
        }
        _ => return None,
    };
    Some(encoded)
}

/// 画布上的 2D 几何与视觉属性。坐标为 `None` 表示尚未落位(前端按 `position` 懒排布)。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CellLayout {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    #[serde(default)]
    pub z_index: i64,
    #[serde(default)]
    pub collapsed: bool,
}

impl CellLayout {
    pub fn is_empty(&self) -> bool {
        self.x.is_none()
            && self.y.is_none()
            && self.width.is_none()
            && self.height.is_none()
            && self.color.is_empty()
            && self.z_index == 0
            && !self.collapsed
    }
}

fn default_edge_side() -> String {
    "auto".into()
}

fn default_from_end() -> String {
    "none".into()
}

fn default_to_end() -> String {
    "arrow".into()
}

fn default_edge_style() -> String {
    "bezier".into()
}

/// 画布中连接两个 cell 的有向/无向边及关系批注。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CanvasEdge {
    pub id: String,
    pub from_cell_id: String,
    #[serde(default = "default_edge_side")]
    pub from_side: String,
    #[serde(default = "default_from_end")]
    pub from_end: String,
    pub to_cell_id: String,
    #[serde(default = "default_edge_side")]
    pub to_side: String,
    #[serde(default = "default_to_end")]
    pub to_end: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub color: String,
    #[serde(default = "default_edge_style")]
    pub style: String,
}

/// 待写入的一条画布边;`id` 缺省时由服务端生成 UUID。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CanvasEdgeInput {
    #[serde(default)]
    pub id: Option<String>,
    pub from_cell_id: String,
    #[serde(default = "default_edge_side")]
    pub from_side: String,
    #[serde(default = "default_from_end")]
    pub from_end: String,
    pub to_cell_id: String,
    #[serde(default = "default_edge_side")]
    pub to_side: String,
    #[serde(default = "default_to_end")]
    pub to_end: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub color: String,
    #[serde(default = "default_edge_style")]
    pub style: String,
}

/// 单个 cell 的高频布局增量更新项。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CellLayoutPatch {
    pub id: String,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub clear_height: bool,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub z_index: Option<i64>,
    #[serde(default)]
    pub collapsed: Option<bool>,
}

/// 轻量画布增量补丁:仅改几何、颜色、折叠态与边,不重写正文投影。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct CanvasPatch {
    #[serde(default)]
    pub cell_layouts: Vec<CellLayoutPatch>,
    #[serde(default)]
    pub edges_upsert: Vec<CanvasEdgeInput>,
    #[serde(default)]
    pub edge_ids_delete: Vec<String>,
}

fn normalize_side(side: &str) -> Result<String> {
    let s = side.trim().to_ascii_lowercase();
    match s.as_str() {
        "" | "auto" => Ok("auto".into()),
        "top" | "right" | "bottom" | "left" => Ok(s),
        _ => Err(bad(&format!("invalid edge side {side:?}"))),
    }
}

fn normalize_end(end: &str, default: &str) -> Result<String> {
    let s = end.trim().to_ascii_lowercase();
    match s.as_str() {
        "" => Ok(default.into()),
        "none" | "arrow" => Ok(s),
        _ => Err(bad(&format!("invalid edge end {end:?}"))),
    }
}

fn normalize_style(style: &str) -> Result<String> {
    let s = style.trim().to_ascii_lowercase();
    match s.as_str() {
        "" | "bezier" => Ok("bezier".into()),
        "straight" | "step" => Ok(s),
        _ => Err(bad(&format!("invalid edge style {style:?}"))),
    }
}

/// 校验并定稿画布边;悬空端点或自环会被拒绝。
pub fn materialize_edges(
    edges: &[CanvasEdgeInput],
    valid_cell_ids: &std::collections::HashSet<&str>,
) -> Result<Vec<CanvasEdge>> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(edges.len());
    for edge in edges {
        let from = edge.from_cell_id.trim();
        let to = edge.to_cell_id.trim();
        if from.is_empty() || to.is_empty() {
            return Err(bad("edge requires both from_cell_id and to_cell_id"));
        }
        if from == to {
            return Err(bad("self-loop edge is not allowed"));
        }
        if !valid_cell_ids.contains(from) || !valid_cell_ids.contains(to) {
            return Err(bad(
                "edge endpoint does not match a visible cell in this entry",
            ));
        }
        let id = match edge
            .id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            Some(id) => id.to_string(),
            None => uuid::Uuid::new_v4().to_string(),
        };
        if !seen.insert(id.clone()) {
            return Err(bad(&format!("edge id {id:?} appears twice")));
        }
        out.push(CanvasEdge {
            id,
            from_cell_id: from.to_string(),
            from_side: normalize_side(&edge.from_side)?,
            from_end: normalize_end(&edge.from_end, "none")?,
            to_cell_id: to.to_string(),
            to_side: normalize_side(&edge.to_side)?,
            to_end: normalize_end(&edge.to_end, "arrow")?,
            label: edge.label.trim().to_string(),
            color: edge.color.trim().to_string(),
            style: normalize_style(&edge.style)?,
        });
    }
    Ok(out)
}

/// 按类型给新 cell 的默认宽高（像素，正文类卡片默认 768px 对齐原 max-w-3xl 宽度）。
pub fn default_dimensions(kind: &str) -> (f64, f64) {
    match kind {
        NoteCell::NAME => (340.0, 160.0),
        GroupCell::NAME => (860.0, 480.0),
        PlanCell::NAME => (768.0, 260.0),
        QuizCell::NAME => (768.0, 280.0),
        ImageCell::NAME => (768.0, 420.0),
        DemoCell::NAME | ExcalidrawCell::NAME => (768.0, 480.0),
        AgentCell::NAME => (768.0, 560.0),
        AcpCell::NAME => (768.0, 560.0),
        _ => (768.0, 220.0),
    }
}

/// 估算卡片在画布上的占用高度（用于自动排布、防重叠及分组框包络计算）。
pub fn estimate_cell_height(kind: &str, content: &str, layout: &CellLayout) -> f64 {
    if layout.collapsed {
        return 56.0;
    }
    if let Some(h) = layout.height {
        return h;
    }
    let (def_w, def_h) = default_dimensions(kind);
    let w = layout.width.unwrap_or(def_w).max(200.0);
    match kind {
        MdCell::NAME | NoteCell::NAME => {
            let chars_per_line = (w / 10.5).max(24.0);
            let visual_lines: f64 = content
                .lines()
                .map(|line| {
                    let len = line.chars().count() as f64;
                    (len / chars_per_line).ceil().max(1.0)
                })
                .sum::<f64>()
                .max(1.0);
            let estimated = 64.0 + visual_lines * 24.0;
            let cap = if kind == NoteCell::NAME { 420.0 } else { 640.0 };
            estimated.clamp(def_h, cap)
        }
        PlanCell::NAME => {
            let steps = PlanCell::decode(content)
                .map(|plan| plan.steps.len())
                .unwrap_or(0);
            (130.0 + steps as f64 * 46.0).clamp(def_h, 640.0)
        }
        _ => def_h,
    }
}

fn resolve_input_boxes(cells: &[CellInput], gap: f64) -> Vec<(usize, (f64, f64, f64, f64))> {
    let mut out = Vec::new();
    let mut fallback_y = 0.0_f64;
    for (idx, c) in cells.iter().enumerate() {
        if c.stored {
            continue;
        }
        let (dw, _) = default_dimensions(&c.kind);
        let w = c.layout.width.unwrap_or(dw);
        let h = estimate_cell_height(&c.kind, &c.content, &c.layout);
        let (x, y) = match (c.layout.x, c.layout.y) {
            (Some(x), Some(y)) => (x, y),
            (x_opt, y_opt) => {
                let x = x_opt.unwrap_or(0.0);
                let y = y_opt.unwrap_or(fallback_y);
                fallback_y = y + h + gap;
                (x, y)
            }
        };
        out.push((idx, (x, y, x + w, y + h)));
    }
    out
}

/// 为缺少坐标的新 cell 计算不重叠的默认画布坐标（用于 Agent 插入或快捷新建）。
pub fn auto_place_layout(
    existing: &[CellInput],
    kind: &str,
    near_cell_id: Option<&str>,
    placement: Option<&str>,
) -> CellLayout {
    let (def_w, def_h) = default_dimensions(kind);
    let gap = 40.0;
    let is_group = kind == GroupCell::NAME;
    let all_boxes = resolve_input_boxes(existing, gap);
    let obstacles: Vec<(f64, f64, f64, f64)> = all_boxes
        .iter()
        .filter(|(idx, _)| is_group || existing[*idx].kind != GroupCell::NAME)
        .map(|(_, rect)| *rect)
        .collect();

    let colliding_bounds = |cx: f64, cy: f64| -> Option<(f64, f64)> {
        let (x1, y1, x2, y2) = (cx, cy, cx + def_w, cy + def_h);
        let mut min_y1 = f64::INFINITY;
        let mut max_y2 = f64::NEG_INFINITY;
        let mut hit = false;
        for &(bx1, by1, bx2, by2) in &obstacles {
            if x1 < bx2 + 12.0 && x2 + 12.0 > bx1 && y1 < by2 + 12.0 && y2 + 12.0 > by1 {
                hit = true;
                min_y1 = min_y1.min(by1);
                max_y2 = max_y2.max(by2);
            }
        }
        hit.then_some((min_y1, max_y2))
    };

    let (x, mut y) = if let Some(anchor_id) = near_cell_id
        && let Some((_, (ax1, ay1, ax2, ay2))) = all_boxes
            .iter()
            .find(|(idx, _)| existing[*idx].id.as_deref() == Some(anchor_id))
    {
        match placement.unwrap_or("right") {
            "left" => (ax1 - def_w - gap, *ay1),
            "above" => (*ax1, ay1 - def_h - gap),
            "below" => (*ax1, ay2 + gap),
            _ => (ax2 + gap, *ay1),
        }
    } else if let Some(max_y) = all_boxes
        .iter()
        .map(|(_, b)| b.3)
        .max_by(|a, b| a.total_cmp(b))
    {
        let min_x = all_boxes
            .iter()
            .filter(|(idx, _)| existing[*idx].kind != GroupCell::NAME)
            .map(|(_, b)| b.0)
            .min_by(|a, b| a.total_cmp(b))
            .unwrap_or(0.0);
        (min_x, max_y + gap)
    } else {
        (0.0, 0.0)
    };

    for _ in 0..32 {
        let Some((min_by1, max_by2)) = colliding_bounds(x, y) else {
            break;
        };
        if placement == Some("above") {
            y = min_by1 - def_h - gap;
        } else {
            y = max_by2 + gap;
        }
    }

    CellLayout {
        x: Some(x.round()),
        y: Some(y.round()),
        width: Some(def_w),
        height: if matches!(
            kind,
            GroupCell::NAME
                | DemoCell::NAME
                | ExcalidrawCell::NAME
                | AgentCell::NAME
                | AcpCell::NAME
        ) {
            Some(def_h)
        } else {
            None
        },
        color: String::new(),
        z_index: if is_group {
            0
        } else {
            existing
                .iter()
                .map(|c| c.layout.z_index)
                .max()
                .unwrap_or(0)
                .max(0)
                + 1
        },
        collapsed: false,
    }
}

/// 根据目标成员卡片集合，计算分组框（group）的包络矩形 `(x, y, width, height)`。
pub fn compute_group_bounds<'a>(
    cells: impl IntoIterator<Item = (&'a str, &'a str, &'a str, bool, &'a CellLayout)>,
    member_ids: &[String],
) -> Option<(f64, f64, f64, f64)> {
    let target: std::collections::HashSet<&str> = member_ids.iter().map(String::as_str).collect();
    if target.is_empty() {
        return None;
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut fallback_y = 0.0_f64;
    let mut matched = 0usize;

    for (id, kind, content, stored, layout) in cells {
        if stored {
            continue;
        }
        let (dw, _) = default_dimensions(kind);
        let w = layout.width.unwrap_or(dw);
        let h = estimate_cell_height(kind, content, layout);
        let (x, y) = match (layout.x, layout.y) {
            (Some(x), Some(y)) => (x, y),
            (x_opt, y_opt) => {
                let x = x_opt.unwrap_or(0.0);
                let y = y_opt.unwrap_or(fallback_y);
                fallback_y = y + h + 32.0;
                (x, y)
            }
        };
        if target.contains(id) {
            matched += 1;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x + w);
            max_y = max_y.max(y + h);
        }
    }

    if matched == 0 {
        return None;
    }

    let pad_x = 36.0;
    let pad_top = 56.0;
    let pad_bottom = 36.0;
    let x = (min_x - pad_x).round();
    let y = (min_y - pad_top).round();
    let width = ((max_x - min_x) + pad_x * 2.0).max(280.0).round();
    let height = ((max_y - min_y) + pad_top + pad_bottom).max(180.0).round();
    Some((x, y, width, height))
}

/// 服务端一键整理画布排布（vertical / grid / dag），返回可直接喂给 `patch_canvas` 的增量补丁。
///
/// 会自动保留分组框先前几何包含的成员关系，并在重排后重新拟合分组框边界。
pub fn arrange_canvas_layouts(
    cells: &[Cell],
    edges: &[CanvasEdge],
    mode: &str,
    columns: Option<usize>,
) -> Result<Vec<CellLayoutPatch>> {
    let mode = mode.trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "vertical" | "grid" | "dag") {
        return Err(bad(&format!(
            "unsupported arrange mode {mode:?}; expected vertical, grid, or dag"
        )));
    }

    let visible: Vec<&Cell> = cells
        .iter()
        .filter(|c| !c.stored && c.kind != GroupCell::NAME)
        .collect();
    if visible.is_empty() {
        return Ok(Vec::new());
    }

    // 记录重排前每个 group 几何包含的非分组卡片（中心点落在 group 内）。
    let mut group_members: Vec<(&Cell, Vec<String>)> = Vec::new();
    for group in cells
        .iter()
        .filter(|c| !c.stored && c.kind == GroupCell::NAME)
    {
        if let (Some(gx), Some(gy)) = (group.layout.x, group.layout.y) {
            let (gdw, gdh) = default_dimensions(GroupCell::NAME);
            let gw = group.layout.width.unwrap_or(gdw);
            let gh = group.layout.height.unwrap_or(gdh);
            let mut members = Vec::new();
            for cell in &visible {
                if let (Some(cx), Some(cy)) = (cell.layout.x, cell.layout.y) {
                    let (dw, _) = default_dimensions(&cell.kind);
                    let cw = cell.layout.width.unwrap_or(dw);
                    let ch = estimate_cell_height(&cell.kind, &cell.content, &cell.layout);
                    let mid_x = cx + cw / 2.0;
                    let mid_y = cy + ch / 2.0;
                    if mid_x >= gx && mid_x <= gx + gw && mid_y >= gy && mid_y <= gy + gh {
                        members.push(cell.id.clone());
                    }
                }
            }
            if !members.is_empty() {
                group_members.push((group, members));
            }
        }
    }

    let mut placed: std::collections::HashMap<String, (f64, f64, f64, f64)> =
        std::collections::HashMap::with_capacity(visible.len());

    match mode.as_str() {
        "vertical" => {
            let gap = 32.0;
            let mut y = 0.0_f64;
            for cell in &visible {
                let (dw, _) = default_dimensions(&cell.kind);
                let w = cell.layout.width.unwrap_or(dw);
                let h = estimate_cell_height(&cell.kind, &cell.content, &cell.layout);
                let x = (-w / 2.0).round();
                placed.insert(cell.id.clone(), (x, y.round(), w, h));
                y += h + gap;
            }
        }
        "grid" => {
            let gap_x = 48.0;
            let gap_y = 40.0;
            let cols = columns
                .unwrap_or(if visible.len() <= 4 { 2 } else { 3 })
                .clamp(1, 8);
            let col_width = visible
                .iter()
                .map(|c| c.layout.width.unwrap_or(default_dimensions(&c.kind).0))
                .fold(768.0_f64, f64::max);
            let mut col_y = vec![0.0_f64; cols];
            for cell in &visible {
                let (dw, _) = default_dimensions(&cell.kind);
                let w = cell.layout.width.unwrap_or(dw);
                let h = estimate_cell_height(&cell.kind, &cell.content, &cell.layout);
                let mut best_col = 0usize;
                for c in 1..cols {
                    if col_y[c] < col_y[best_col] {
                        best_col = c;
                    }
                }
                let x = (best_col as f64 * (col_width + gap_x)).round();
                let y = col_y[best_col].round();
                placed.insert(cell.id.clone(), (x, y, w, h));
                col_y[best_col] = y + h + gap_y;
            }
        }
        "dag" => {
            let gap_x = 120.0;
            let gap_y = 44.0;
            let id_set: std::collections::HashSet<&str> =
                visible.iter().map(|c| c.id.as_str()).collect();
            let mut in_degree: std::collections::HashMap<&str, usize> =
                visible.iter().map(|c| (c.id.as_str(), 0usize)).collect();
            let mut adj: std::collections::HashMap<&str, Vec<&str>> = visible
                .iter()
                .map(|c| (c.id.as_str(), Vec::new()))
                .collect();
            for edge in edges {
                let from = edge.from_cell_id.as_str();
                let to = edge.to_cell_id.as_str();
                if from != to && id_set.contains(from) && id_set.contains(to) {
                    adj.entry(from).or_default().push(to);
                    *in_degree.entry(to).or_insert(0) += 1;
                }
            }
            let mut layer_of: std::collections::HashMap<&str, usize> =
                std::collections::HashMap::new();
            let mut queue: std::collections::VecDeque<&str> = std::collections::VecDeque::new();
            for cell in &visible {
                if in_degree.get(cell.id.as_str()).copied().unwrap_or(0) == 0 {
                    queue.push_back(cell.id.as_str());
                    layer_of.insert(cell.id.as_str(), 0);
                }
            }
            while let Some(cur) = queue.pop_front() {
                let cur_layer = layer_of.get(cur).copied().unwrap_or(0);
                if let Some(neighbors) = adj.get(cur) {
                    for &next in neighbors {
                        let entry = layer_of.entry(next).or_insert(0);
                        if cur_layer + 1 > *entry {
                            *entry = cur_layer + 1;
                        }
                        if let Some(deg) = in_degree.get_mut(next) {
                            *deg = deg.saturating_sub(1);
                            if *deg == 0 {
                                queue.push_back(next);
                            }
                        }
                    }
                }
            }
            let max_layer = layer_of.values().copied().max().unwrap_or(0);
            for cell in &visible {
                layer_of.entry(cell.id.as_str()).or_insert(max_layer + 1);
            }
            let mut buckets: std::collections::BTreeMap<usize, Vec<&Cell>> =
                std::collections::BTreeMap::new();
            for cell in &visible {
                let layer = layer_of.get(cell.id.as_str()).copied().unwrap_or(0);
                buckets.entry(layer).or_default().push(*cell);
            }
            let mut cur_x = 0.0_f64;
            for (_, layer_cells) in buckets {
                let col_w = layer_cells
                    .iter()
                    .map(|c| c.layout.width.unwrap_or(default_dimensions(&c.kind).0))
                    .fold(340.0_f64, f64::max);
                let total_h: f64 = layer_cells
                    .iter()
                    .map(|c| estimate_cell_height(&c.kind, &c.content, &c.layout))
                    .sum::<f64>()
                    + gap_y * layer_cells.len().saturating_sub(1) as f64;
                let mut cur_y = (-total_h / 2.0).round();
                for cell in layer_cells {
                    let (dw, _) = default_dimensions(&cell.kind);
                    let w = cell.layout.width.unwrap_or(dw);
                    let h = estimate_cell_height(&cell.kind, &cell.content, &cell.layout);
                    placed.insert(cell.id.clone(), (cur_x.round(), cur_y.round(), w, h));
                    cur_y += h + gap_y;
                }
                cur_x += col_w + gap_x;
            }
        }
        _ => unreachable!(),
    }

    let mut patches: Vec<CellLayoutPatch> = visible
        .iter()
        .filter_map(|cell| {
            let &(x, y, w, _) = placed.get(&cell.id)?;
            Some(CellLayoutPatch {
                id: cell.id.clone(),
                x: Some(x),
                y: Some(y),
                width: Some(w),
                height: None,
                clear_height: false,
                color: None,
                z_index: None,
                collapsed: None,
            })
        })
        .collect();

    // 重新拟合每个分组框以继续包裹其成员卡片
    for (group, members) in group_members {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut matched = 0usize;
        for member_id in &members {
            if let Some(&(mx, my, mw, mh)) = placed.get(member_id) {
                matched += 1;
                min_x = min_x.min(mx);
                min_y = min_y.min(my);
                max_x = max_x.max(mx + mw);
                max_y = max_y.max(my + mh);
            }
        }
        if matched > 0 {
            let pad_x = 36.0;
            let pad_top = 56.0;
            let pad_bottom = 36.0;
            patches.push(CellLayoutPatch {
                id: group.id.clone(),
                x: Some((min_x - pad_x).round()),
                y: Some((min_y - pad_top).round()),
                width: Some(((max_x - min_x) + pad_x * 2.0).max(280.0).round()),
                height: Some(((max_y - min_y) + pad_top + pad_bottom).max(180.0).round()),
                clear_height: false,
                color: None,
                z_index: None,
                collapsed: None,
            });
        }
    }

    Ok(patches)
}

/// 存储里的一行 cell。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Cell {
    #[serde(default)]
    pub title: String,
    pub id: String,
    pub position: i64,
    pub kind: String,
    /// 存储正文(Markdown)。
    pub content: String,
    /// 收纳:属于这篇词条,但不在正文的 cell 序列里显示,也不进投影。
    #[serde(default)]
    pub stored: bool,
    /// 2D 画布几何与视觉属性。
    #[serde(default)]
    pub layout: CellLayout,
}

/// An entry placement of a standalone cell.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CellReference {
    pub entry_id: String,
    pub title: String,
    pub stored: bool,
    pub recycled: bool,
}

/// Optimistic edit of the typed cell body.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CellBodyEdit {
    pub kind: String,
    pub expected_body: serde_json::Value,
    pub body: serde_json::Value,
}

/// 待写入的 cell:没有 `id` 的会分到新 id。
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct CellInput {
    #[serde(default)]
    pub id: Option<String>,
    pub kind: String,
    pub content: String,
    #[serde(default)]
    pub stored: bool,
    #[serde(default)]
    pub layout: CellLayout,
}

/// 给待写入的 cell 定稿:类型必须已注册(正文可以为空),id 缺省则新分、
/// 重复则拒绝;位置按给出顺序编号。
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
            title: String::new(),
            id,
            position: position as i64,
            kind: cell.kind.clone(),
            content: cell.content.clone(),
            stored: cell.stored,
            layout: cell.layout.clone(),
        });
    }
    Ok(out)
}

/// 词条正文 = 显示中的 cell 按顺序以空行拼接;收纳的 cell 不进投影。
pub fn project<'a>(cells: impl IntoIterator<Item = &'a Cell>) -> String {
    cells
        .into_iter()
        .filter(|cell| !cell.stored)
        .map(|cell| cell_text(&cell.kind, &cell.content).trim().to_string())
        .filter(|content| !content.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(id: &str, kind: &str, content: &str) -> Cell {
        Cell {
            title: String::new(),
            id: id.into(),
            position: 0,
            kind: kind.into(),
            content: content.into(),
            stored: false,
            layout: CellLayout::default(),
        }
    }

    const ENTRY: &str = "11111111-1111-4111-8111-111111111111";
    const PIC: &str = "22222222-2222-4222-8222-222222222222";
    const APP: &str = "33333333-3333-4333-8333-333333333333";

    fn attachments() -> Vec<AttachmentInfo> {
        vec![
            AttachmentInfo {
                id: PIC.into(),
                mime: "image/png".into(),
                filename: "plot.png".into(),
            },
            AttachmentInfo {
                id: APP.into(),
                mime: crate::attachments::DEMO_MIME.into(),
                filename: "Slider.tsx".into(),
            },
        ]
    }

    fn owned(attachment: &str, filename: &str) -> AttachmentBody {
        AttachmentBody {
            entry_id: ENTRY.into(),
            attachment_id: attachment.into(),
            filename: filename.into(),
        }
    }

    fn image(attachment: &str, filename: &str) -> String {
        ImageCell::encode(&owned(attachment, filename)).unwrap()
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
    fn attachment_cells_round_trip_through_the_markdown_the_renderer_knows() {
        let picture = image(PIC, "plot.png");
        let demo = DemoCell::encode(&owned(APP, "Slider.tsx")).unwrap();
        assert_eq!(picture, format!("![plot.png](wiki-attach://{ENTRY}/{PIC})"));
        assert!(demo.starts_with("```wiki-demo\nwiki-demo://"));
        assert_eq!(
            CellBody::parse(ImageCell::NAME, &picture).unwrap(),
            CellBody::Image(owned(PIC, "plot.png"))
        );
        assert_eq!(
            CellBody::parse(DemoCell::NAME, &demo).unwrap().kind(),
            DemoCell::NAME
        );
        assert!(CellBody::parse(ImageCell::NAME, "just text").is_err());
    }

    #[test]
    fn a_body_becomes_cells_by_what_stands_on_its_own() {
        let demo = DemoCell::encode(&owned(APP, "Slider.tsx")).unwrap();
        let body = format!(
            "# 标题\n\n开头一句，图在这里 {pic} 继续写。\n\n{pic}\n\n{demo}\n\n结尾",
            pic = image(PIC, "plot.png")
        );
        let cells = from_body(ENTRY, &body, &attachments());
        let shape: Vec<(&str, bool)> = cells
            .iter()
            .map(|cell| (cell.kind.as_str(), cell.stored))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("md", false),
                ("image", false),
                ("demo", false),
                ("md", false),
                // The inline image; both attachments are named, so nothing else.
                ("image", true),
            ]
        );
        assert_eq!(
            cells[0].content,
            format!(
                "# 标题\n\n开头一句，图在这里 {} 继续写。",
                image(PIC, "plot.png")
            )
        );
        assert_eq!(cells[1].content, image(PIC, "plot.png"));
        assert_eq!(cells[2].content, demo);
        assert_eq!(cells[3].content, "结尾");
        assert_eq!(cells[4].content, image(PIC, "plot.png"));

        // An attachment the body never names still gets a stored cell.
        let cells = from_body(ENTRY, "只有文字", &attachments());
        assert_eq!(
            cells
                .iter()
                .map(|cell| (cell.kind.as_str(), cell.stored))
                .collect::<Vec<_>>(),
            vec![("md", false), ("image", true), ("demo", true)]
        );
        assert_eq!(cells[0].content, "只有文字");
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
        let out = rebuild(&cells, ENTRY, edited, &[]);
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
        let out = rebuild(&single, ENTRY, "新正文", &[]);
        assert_eq!(out[0].id.as_deref(), Some("m1"));

        // A plan cell whose text was removed is gone, not resurrected.
        assert_eq!(rebuild(&cells, ENTRY, "完全不同的正文", &[])[0].kind, "md");
        assert_eq!(rebuild(&cells, ENTRY, "完全不同的正文", &[]).len(), 1);
    }

    #[test]
    fn stored_cells_survive_whole_body_edits_and_join_the_flow_when_shown() {
        let mut kept = cell("s1", "image", &image(PIC, "plot.png"));
        kept.stored = true;
        let cells = vec![cell("m1", "md", "正文"), kept];
        // Stored cells are not part of the body.
        assert_eq!(project(&cells), "正文");

        // An edit that does not show the image keeps it stored, and the
        // attachment the body never names gets a stored cell of its own.
        let out = rebuild(&cells, ENTRY, "正文改了", &attachments());
        let stored: Vec<&CellInput> = out.iter().filter(|cell| cell.stored).collect();
        assert_eq!(
            stored
                .iter()
                .map(|cell| (cell.kind.as_str(), cell.id.as_deref()))
                .collect::<Vec<_>>(),
            vec![("image", Some("s1")), ("demo", None)]
        );
        assert_eq!(
            out.iter().find(|cell| !cell.stored).unwrap().id.as_deref(),
            Some("m1")
        );

        // Writing the image on its own line in the whole-document editor
        // moves that same cell into the flow instead of making a second one.
        let out = rebuild(
            &cells,
            ENTRY,
            &format!("正文\n\n{}\n\n后文", image(PIC, "plot.png")),
            &attachments(),
        );
        let shown: Vec<&CellInput> = out.iter().filter(|cell| !cell.stored).collect();
        assert_eq!(
            shown[1].id.as_deref(),
            Some("s1"),
            "the stored cell is reused"
        );
        assert_eq!(
            out.iter()
                .filter(|cell| cell.stored)
                .map(|cell| cell.kind.as_str())
                .collect::<Vec<_>>(),
            vec!["demo"],
            "a cell is either stored or shown"
        );
    }

    #[test]
    fn a_quiz_cell_is_json_and_shows_in_the_body_as_markdown() {
        let json = r#"{"_id":"q1","type":"A1","question":"题干","options":[{"oid":"A","text":"A. 甲"}],"answer":"A"}"#;
        let quiz = cell("c1", QuizCell::NAME, json);
        assert!(matches!(
            CellBody::parse(QuizCell::NAME, json).unwrap(),
            CellBody::Quiz(Some(_))
        ));
        let body = project([&quiz]);
        assert!(
            body.contains("题干") && body.contains("**答案：A**"),
            "{body}"
        );
        assert!(!body.contains("_id"), "{body}");
        // A body that still shows the question keeps the cell in place.
        let rebuilt = rebuild(&[quiz], "e", &format!("前言\n\n{body}\n\n后记"), &[]);
        assert_eq!(
            rebuilt.iter().filter(|c| c.kind == QuizCell::NAME).count(),
            1
        );
        assert!(
            CellBody::parse(QuizCell::NAME, "{\"type\":\"A1\"}").is_err(),
            "no id"
        );
    }

    #[test]
    fn a_drawing_cell_keeps_its_block_text_and_owns_its_attachment() {
        const DRAWING: &str = "44444444-4444-4444-8444-444444444444";
        let block = crate::attachments::excalidraw_markdown_ref(
            ENTRY,
            DRAWING,
            "架构.excalidraw",
            "入口\n出口",
        );
        let body = ExcalidrawCell::decode(&block).unwrap();
        assert_eq!(body.attachment_id, DRAWING);
        assert_eq!(body.filename, "架构.excalidraw");
        let cell = cell("d1", ExcalidrawCell::NAME, &block);
        assert_eq!(project([&cell]), block, "the text shows in the body");

        let mut owned = attachments();
        owned.push(AttachmentInfo {
            id: DRAWING.into(),
            mime: crate::attachments::EXCALIDRAW_MIME.into(),
            filename: "架构.excalidraw".into(),
        });
        // A block in the whole-document editor is cut into a cell of its own.
        let cut = from_body(ENTRY, &format!("前言\n\n{block}\n\n后记"), &owned);
        assert_eq!(
            cut.iter()
                .filter(|cell| !cell.stored)
                .map(|cell| cell.kind.as_str())
                .collect::<Vec<_>>(),
            vec!["md", ExcalidrawCell::NAME, "md"]
        );
        assert_eq!(
            cut.iter()
                .find(|cell| cell.kind == ExcalidrawCell::NAME)
                .unwrap()
                .content,
            block
        );
        // An attachment the body never names gets a stored drawing cell.
        let stored = from_body(ENTRY, "只有文字", &owned);
        let drawing = stored
            .iter()
            .find(|cell| cell.kind == ExcalidrawCell::NAME)
            .unwrap();
        assert!(drawing.stored);
        assert!(crate::attachments::references(
            &drawing.content,
            ENTRY,
            ENTRY,
            DRAWING
        ));
        assert!(ExcalidrawCell::decode("```wiki-demo\nwiki-demo://a/b\n```").is_err());
        assert!(ExcalidrawCell::decode("```wiki-excalidraw\nnope\n```").is_err());
    }

    #[test]
    fn every_cell_kind_round_trips_an_empty_default() {
        let cases = [
            (MdCell::NAME, serde_json::json!("")),
            (NoteCell::NAME, serde_json::json!("")),
            (GroupCell::NAME, serde_json::json!({"label": ""})),
            (GroupCell::NAME, serde_json::Value::Null),
            (
                PlanCell::NAME,
                serde_json::json!({"steps": [], "notes": ""}),
            ),
            (
                ImageCell::NAME,
                serde_json::json!({"entry_id": "", "attachment_id": "", "filename": ""}),
            ),
            (
                DemoCell::NAME,
                serde_json::json!({"entry_id": "", "attachment_id": "", "filename": ""}),
            ),
            (
                ExcalidrawCell::NAME,
                serde_json::json!({"entry_id": "", "attachment_id": "", "filename": ""}),
            ),
            (QuizCell::NAME, serde_json::Value::Null),
            (QuizCell::NAME, serde_json::json!({})),
            (
                AgentCell::NAME,
                serde_json::json!({"agent_id": "", "agent_path": ""}),
            ),
            (AgentCell::NAME, serde_json::Value::Null),
            (
                AcpCell::NAME,
                serde_json::json!({"session_id": "", "title": "", "harness_id": "", "harness_name": ""}),
            ),
            (AcpCell::NAME, serde_json::Value::Null),
        ];
        for (kind, body) in cases {
            let encoded = encode_json(kind, &body).unwrap().unwrap();
            assert!(
                encoded.is_empty(),
                "{kind} empty cell encodes to empty content"
            );
            let parsed = CellBody::parse(kind, &encoded).unwrap();
            assert_eq!(parsed.kind(), kind);
            assert!(cell_text(kind, &encoded).is_empty());
        }
        assert!(
            encode_json(QuizCell::NAME, &serde_json::json!({"type": "A1"}))
                .unwrap()
                .is_err()
        );
    }

    #[test]
    fn agent_cell_projects_handle_and_transcript_and_survives_rebuild() {
        let body = AgentBody {
            agent_id: "550e8400-e29b-41d4-a716-446655440000".into(),
            agent_path: "/root/researcher".into(),
            transcript: "**用户**\n\n分析基因表达差异\n\n**助手**\n\n已定位关键通路。".into(),
        };
        let encoded = AgentCell::encode(&body).unwrap();
        assert_eq!(AgentCell::decode(&encoded).unwrap(), body);

        let agent = cell("a1", AgentCell::NAME, &encoded);
        let projected = project([&agent]);
        assert!(
            projected.contains("> Agent: `/root/researcher`"),
            "{projected}"
        );
        assert!(projected.contains("分析基因表达差异"), "{projected}");
        assert!(projected.contains("已定位关键通路。"), "{projected}");
        assert!(!projected.contains("agent_id"), "{projected}");

        let rebuilt = rebuild(&[agent], "e", &format!("前言\n\n{projected}\n\n后记"), &[]);
        assert_eq!(
            rebuilt.iter().filter(|c| c.kind == AgentCell::NAME).count(),
            1
        );
        assert_eq!(rebuilt[1].id.as_deref(), Some("a1"));
    }

    #[test]
    fn acp_cell_projects_title_and_transcript_and_survives_rebuild() {
        let body = AcpBody {
            session_id: "s1".into(),
            title: "重构解析器".into(),
            harness_id: "codex".into(),
            harness_name: "Codex".into(),
            transcript: "**用户**\n\n修复空指针\n\n**助手**\n\n已补上判空。".into(),
        };
        let encoded = AcpCell::encode(&body).unwrap();
        assert_eq!(AcpCell::decode(&encoded).unwrap(), body);
        assert_eq!(
            AcpCell::decode(r#"{"session_id":"s1"}"#).unwrap().label(),
            "s1"
        );

        let session = cell("p1", AcpCell::NAME, &encoded);
        let projected = project([&session]);
        assert!(
            projected.contains("> ACP: `Codex · 重构解析器`"),
            "{projected}"
        );
        assert!(projected.contains("修复空指针"), "{projected}");
        assert!(projected.contains("已补上判空。"), "{projected}");
        assert!(!projected.contains("session_id"), "{projected}");

        let rebuilt = rebuild(
            &[session],
            "e",
            &format!("前言\n\n{projected}\n\n后记"),
            &[],
        );
        assert_eq!(
            rebuilt.iter().filter(|c| c.kind == AcpCell::NAME).count(),
            1
        );
        assert_eq!(rebuilt[1].id.as_deref(), Some("p1"));
    }

    #[test]
    fn extract_agent_transcript_keeps_only_user_prompts_and_assistant_text() {
        use agentik_types::{ContentBlock, Message, MessageOrigin, Role};

        let msg = |role: Role, origin: MessageOrigin, content: Vec<ContentBlock>| Message {
            id: "m".into(),
            type_: "message".into(),
            role,
            origin,
            content,
            model: None,
            stop_reason: None,
            stop_sequence: None,
            usage: None,
            request_id: None,
        };

        let messages = vec![
            msg(
                Role::User,
                MessageOrigin::User,
                vec![ContentBlock::Text {
                    text: format!(
                        "请总结免疫检查点抑制剂机制{CONTEXT_ATTACHMENT_MARKER}[{{\"kind\":\"article\"}}]"
                    ),
                }],
            ),
            msg(
                Role::User,
                MessageOrigin::System,
                vec![ContentBlock::Text {
                    text: "harness feedback should be ignored".into(),
                }],
            ),
            msg(
                Role::Assistant,
                MessageOrigin::User,
                vec![
                    ContentBlock::Thinking {
                        thinking: "internal chain of thought".into(),
                        signature: String::new(),
                    },
                    ContentBlock::ToolUse {
                        id: "t1".into(),
                        name: "wiki_search".into(),
                        input: serde_json::json!({"q": "PD-1"}),
                    },
                    ContentBlock::Text {
                        text: "PD-1/PD-L1 阻断可恢复 T 细胞活性。".into(),
                    },
                ],
            ),
            msg(
                Role::User,
                MessageOrigin::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: "t1".into(),
                    content: Some("raw tool output".into()),
                    is_error: None,
                }],
            ),
        ];

        let transcript = extract_agent_transcript(&messages);
        assert!(transcript.contains("**用户**\n\n请总结免疫检查点抑制剂机制"));
        assert!(transcript.contains("**助手**\n\nPD-1/PD-L1 阻断可恢复 T 细胞活性。"));
        assert!(!transcript.contains("用户明确附加的参考资料"));
        assert!(!transcript.contains("harness feedback"));
        assert!(!transcript.contains("internal chain of thought"));
        assert!(!transcript.contains("wiki_search"));
        assert!(!transcript.contains("raw tool output"));
    }
}
