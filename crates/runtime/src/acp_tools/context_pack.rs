//! Research context packaging & Wiki 2D canvas auto-attachment for `acp_dispatch`.
//!
//! Turns Autonomics's information layer (Wiki entries, local Bibliography
//! citekeys, workspace file paths, and the local `/mcp` server) into a structured,
//! bounded brief for external ACP harnesses, and optionally mounts the
//! dispatched ACP session directly onto the target Wiki 2D canvas as a live
//! `acp` cell with a labeled edge.

use std::path::Path;
use std::sync::Arc;

use local_fs::LocalStore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use wiki::cells::{AcpBody, AcpCell, CanvasEdgeInput, CellInput, CellKind, auto_place_layout};

use super::truncate_chars;
use crate::fs_tools::FsSpace;

const MAX_WIKI_ENTRIES: usize = 8;
const MAX_WIKI_PREVIEW_CHARS: usize = 600;
const MAX_BIB_CITEKEYS: usize = 20;
const MAX_FILE_PATHS: usize = 20;

/// Optional information-layer handles wired into [`crate::acp_tools`] from
/// [`crate::SharedInfra`]. All fields are optional so standalone unit tests can
/// exercise ACP tools without opening every subsystem.
#[derive(Clone, Default)]
pub struct AcpContextSources {
    pub wiki: Option<Arc<wiki::service::WikiHandle>>,
    pub bib: Option<Arc<bib_base::BibShared>>,
    pub workspace: Option<Arc<LocalStore>>,
    pub browser_downloads: Option<Arc<LocalStore>>,
}

/// Explicit research references packed into an external ACP harness prompt.
#[derive(Debug, Default, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct DispatchContextRefs {
    /// Exact Wiki entry titles or UUIDs whose summaries should be packed into the brief.
    #[serde(default)]
    pub wiki_entries: Vec<String>,
    /// Local bibliography citekeys (e.g. `smith2024gwas` or `@smith2024gwas`) to resolve.
    #[serde(default)]
    pub bib_citekeys: Vec<String>,
    /// Workspace or `browser-downloads` file paths (e.g. `work/cohort.tsv`) to inspect
    /// and pass as host paths to the external harness.
    #[serde(default, alias = "vfs_paths")]
    pub file_paths: Vec<String>,
}

/// Summary of what context references resolved cleanly when packaging a brief.
#[derive(Debug, Default, Clone, Serialize)]
pub struct PackedContextSummary {
    pub wiki_entries_packed: Vec<String>,
    pub bib_citekeys_packed: Vec<String>,
    pub file_paths_packed: Vec<String>,
    pub unresolved: Vec<String>,
    pub mcp_hint_included: bool,
}

/// Outcome of attaching a dispatched ACP session to a Wiki entry's 2D canvas.
#[derive(Debug, Clone, Serialize)]
pub struct WikiAttachOutcome {
    pub entry_id: String,
    pub cell_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge_id: Option<String>,
    pub already_attached: bool,
}

/// Build a bounded `## Autonomics Research Context` prompt header when the
/// caller supplied `context_refs`, a resolvable `wiki_entry_id`, or enabled
/// local MCP attachment. Returns `None` when there is nothing to prepend.
pub async fn build_research_context_header(
    sources: &AcpContextSources,
    default_data_dir: &Path,
    refs: Option<&DispatchContextRefs>,
    wiki_entry_id: Option<&str>,
    attach_mcp: bool,
) -> (Option<String>, PackedContextSummary) {
    let mut summary = PackedContextSummary::default();
    let mut sections: Vec<String> = Vec::new();

    // 1. Wiki entries (primary target entry first, then explicit context_refs).
    let mut wiki_queries: Vec<String> = Vec::new();
    if let Some(primary) = wiki_entry_id.map(str::trim).filter(|s| !s.is_empty()) {
        wiki_queries.push(primary.to_string());
    }
    if let Some(r) = refs {
        for item in &r.wiki_entries {
            let trimmed = item.trim();
            if !trimmed.is_empty() && !wiki_queries.iter().any(|existing| existing == trimmed) {
                wiki_queries.push(trimmed.to_string());
            }
        }
    }
    if !wiki_queries.is_empty()
        && let Some(wiki) = &sources.wiki
    {
        let mut lines = Vec::new();
        let mut seen_ids = std::collections::HashSet::new();
        for raw in wiki_queries.into_iter().take(MAX_WIKI_ENTRIES) {
            let resolved = resolve_wiki_entry(wiki, &raw).await;
            match resolved {
                Some(entry) => {
                    let id_str = entry.id.clone();
                    if !seen_ids.insert(entry.id) {
                        continue;
                    }
                    summary
                        .wiki_entries_packed
                        .push(format!("{} ({id_str})", entry.title));
                    let tags = if entry.tags.is_empty() {
                        String::new()
                    } else {
                        format!(" | tags: {}", entry.tags.join(", "))
                    };
                    let (preview, truncated) =
                        truncate_chars(entry.content.trim(), MAX_WIKI_PREVIEW_CHARS);
                    let suffix = if truncated { "…" } else { "" };
                    let snippet = if preview.is_empty() {
                        "(empty body)".to_string()
                    } else {
                        preview.replace('\n', " ")
                    };
                    lines.push(format!(
                        "- **{}** (`id={id_str}`{tags}): {snippet}{suffix}",
                        entry.title
                    ));
                }
                None => {
                    // Only flag unresolved if the caller explicitly asked via context_refs
                    // (a synthetic test wiki_entry_id on its own should not be noisy).
                    if refs.is_some_and(|r| r.wiki_entries.iter().any(|x| x.trim() == raw)) {
                        summary.unresolved.push(format!("wiki:{raw}"));
                    }
                }
            }
        }
        if !lines.is_empty() {
            sections.push(format!("### Referenced Wiki Entries\n{}", lines.join("\n")));
        }
    }

    // 2. Bibliography citekeys.
    if let Some(r) = refs
        && !r.bib_citekeys.is_empty()
        && let Some(bib) = &sources.bib
    {
        let normalized: Vec<String> = r
            .bib_citekeys
            .iter()
            .map(|c| c.trim().trim_start_matches('@').to_string())
            .filter(|c| !c.is_empty())
            .take(MAX_BIB_CITEKEYS)
            .collect();
        if !normalized.is_empty() {
            match bib.bib.find_by_citekeys(&normalized).await {
                Ok(articles) => {
                    let mut found_keys = std::collections::HashSet::new();
                    let mut lines = Vec::new();
                    for article in articles {
                        let ck = article
                            .citekey
                            .clone()
                            .unwrap_or_else(|| article.id.clone());
                        found_keys.insert(ck.to_ascii_lowercase());
                        summary.bib_citekeys_packed.push(ck.clone());
                        let year = article
                            .year
                            .map(|y| y.to_string())
                            .unwrap_or_else(|| "n.d.".into());
                        let venue = article.journal.as_deref().unwrap_or("");
                        let venue_part = if venue.is_empty() {
                            String::new()
                        } else {
                            format!(", *{venue}*")
                        };
                        let id_summary: Vec<String> = article
                            .identifiers
                            .iter()
                            .take(2)
                            .map(|id| format!("{:?}:{}", id.kind, id.value))
                            .collect();
                        let ids_part = if id_summary.is_empty() {
                            String::new()
                        } else {
                            format!(" [{}]", id_summary.join(", "))
                        };
                        lines.push(format!(
                            "- `[@{ck}]` ({year}{venue_part}) {}{ids_part}",
                            article.title
                        ));
                    }
                    for wanted in &normalized {
                        if !found_keys.contains(&wanted.to_ascii_lowercase()) {
                            summary.unresolved.push(format!("bib:{wanted}"));
                        }
                    }
                    if !lines.is_empty() {
                        sections.push(format!("### Referenced Bibliography\n{}", lines.join("\n")));
                    }
                }
                Err(err) => {
                    tracing::debug!(%err, "acp_dispatch: bib citekey lookup failed");
                }
            }
        }
    }

    // 3. Workspace / browser-downloads file pointers (stat + direct host path).
    if let Some(r) = refs
        && !r.file_paths.is_empty()
    {
        let fs_space = sources
            .workspace
            .as_ref()
            .map(|ws| FsSpace::new(Arc::clone(ws), sources.browser_downloads.clone()));
        let mut lines = Vec::new();
        for raw in r
            .file_paths
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .take(MAX_FILE_PATHS)
        {
            let (stat_note, host_hint) = if let Some(space) = &fs_space {
                match space.resolve_host_path(raw) {
                    Ok(host) => match tokio::fs::metadata(&host).await {
                        Ok(meta) => {
                            summary.file_paths_packed.push(raw.to_string());
                            let canonical = host.canonicalize().unwrap_or(host);
                            let note = if meta.is_dir() {
                                "directory".to_string()
                            } else {
                                format!("{} bytes", meta.len())
                            };
                            (note, Some(canonical))
                        }
                        Err(_) => {
                            summary.unresolved.push(format!("file:{raw}"));
                            ("not found in workspace".to_string(), Some(host))
                        }
                    },
                    Err(_) => {
                        summary.unresolved.push(format!("file:{raw}"));
                        ("invalid workspace path".to_string(), None)
                    }
                }
            } else {
                let fallback = resolve_fallback_host_path(default_data_dir, raw);
                summary.file_paths_packed.push(raw.to_string());
                ("unverified".to_string(), fallback)
            };
            let host_part = host_hint
                .map(|p| format!(" -> host path `{}`", p.display()))
                .unwrap_or_default();
            lines.push(format!("- `{raw}` ({stat_note}){host_part}"));
        }
        if !lines.is_empty() {
            sections.push(format!("### Referenced Files\n{}", lines.join("\n")));
        }
    }

    // 4. Local Research Information Layer MCP hint.
    if attach_mcp && (!sections.is_empty() || wiki_entry_id.is_some()) {
        summary.mcp_hint_included = true;
        let artifact_hint = match wiki_entry_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(eid) => format!(
                " When you produce key figures, tables, or scripts, register them via MCP `wiki_attach_artifact` with `entry_id: \"{eid}\"`."
            ),
            None => String::new(),
        };
        sections.push(format!(
            "### Autonomics Research MCP\n\
             This session has Autonomics's local Research Information Layer MCP attached (read-only Wiki `wiki_search`/`wiki_get`, local Bibliography `bib_search_library`/`bib_get_article`/`bib_resolve_citekeys`, and `wiki_attach_artifact`). Use it whenever you need exact literature details or curated Wiki notes.{artifact_hint}"
        ));
    }

    if sections.is_empty() {
        return (None, summary);
    }

    let header = format!(
        "## Autonomics Research Context\n\n{}\n\n---\n\n## Task\n\n",
        sections.join("\n\n")
    );
    (Some(header), summary)
}

/// Attach `session_summary` as a live `acp` cell on the Wiki entry named by
/// `wiki_entry_id` (UUID or exact title). Idempotent: if an `acp` cell for this
/// `session_id` already exists on the entry, returns its existing cell ID.
pub async fn attach_session_to_wiki_canvas(
    wiki: &wiki::service::WikiHandle,
    wiki_entry_ref: &str,
    session: &acp::SessionSummary,
    near_cell_id: Option<&str>,
    edge_label: Option<&str>,
) -> Result<WikiAttachOutcome, String> {
    let entry = resolve_wiki_entry(wiki, wiki_entry_ref)
        .await
        .ok_or_else(|| format!("Wiki entry `{wiki_entry_ref}` not found"))?;
    let entry_uuid = uuid::Uuid::parse_str(&entry.id)
        .map_err(|e| format!("invalid Wiki entry UUID `{}`: {e}", entry.id))?;
    let doc = wiki
        .get_cell_document(entry_uuid)
        .await
        .map_err(|e| format!("load Wiki entry cells: {e}"))?;

    // Idempotency check: reuse existing `acp` cell if this session is already mounted.
    for existing in &doc.cells {
        if existing.kind == AcpCell::NAME
            && let Ok(body) = AcpCell::decode(&existing.content)
            && body.session_id == session.id
        {
            return Ok(WikiAttachOutcome {
                entry_id: entry.id.to_string(),
                cell_id: existing.id.clone(),
                edge_id: None,
                already_attached: true,
            });
        }
    }

    let mut cell_inputs: Vec<CellInput> = doc
        .cells
        .iter()
        .map(|c| CellInput {
            id: (!c.id.is_empty()).then(|| c.id.clone()),
            kind: c.kind.clone(),
            content: c.content.clone(),
            stored: c.stored,
            layout: c.layout.clone(),
        })
        .collect();

    let mut edge_inputs: Vec<CanvasEdgeInput> = doc
        .edges
        .iter()
        .map(|e| CanvasEdgeInput {
            id: Some(e.id.clone()),
            from_cell_id: e.from_cell_id.clone(),
            from_side: e.from_side.clone(),
            from_end: e.from_end.clone(),
            to_cell_id: e.to_cell_id.clone(),
            to_side: e.to_side.clone(),
            to_end: e.to_end.clone(),
            label: e.label.clone(),
            color: e.color.clone(),
            style: e.style.clone(),
        })
        .collect();

    let anchor_id = near_cell_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|id| {
            cell_inputs
                .iter()
                .any(|c| c.id.as_deref() == Some(*id) && !c.stored)
        });

    let layout = auto_place_layout(&cell_inputs, AcpCell::NAME, anchor_id, Some("right"));
    let body = AcpBody {
        session_id: session.id.clone(),
        title: session.title.clone(),
        harness_id: session.harness_id.clone(),
        harness_name: session.harness_name.clone(),
        transcript: String::new(),
    };
    let encoded = AcpCell::encode(&body).map_err(|e| format!("encode ACP cell body: {e}"))?;
    let new_cell_id = uuid::Uuid::new_v4().to_string();
    cell_inputs.push(CellInput {
        id: Some(new_cell_id.clone()),
        kind: AcpCell::NAME.to_string(),
        content: encoded,
        stored: false,
        layout,
    });

    let edge_id = anchor_id.map(|anchor| {
        let eid = uuid::Uuid::new_v4().to_string();
        let label = edge_label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("ACP run")
            .to_string();
        edge_inputs.push(CanvasEdgeInput {
            id: Some(eid.clone()),
            from_cell_id: anchor.to_string(),
            from_side: "auto".into(),
            from_end: "none".into(),
            to_cell_id: new_cell_id.clone(),
            to_side: "auto".into(),
            to_end: "arrow".into(),
            label,
            color: String::new(),
            style: "bezier".into(),
        });
        eid
    });

    wiki.set_cells_and_edges(entry_uuid, cell_inputs, Some(edge_inputs), doc.entry.mtime)
        .await
        .map_err(|e| format!("save Wiki ACP cell: {e}"))?;

    Ok(WikiAttachOutcome {
        entry_id: entry.id.to_string(),
        cell_id: new_cell_id,
        edge_id,
        already_attached: false,
    })
}

async fn resolve_wiki_entry(
    wiki: &wiki::service::WikiHandle,
    id_or_title: &str,
) -> Option<wiki::storage::types::KnowledgeEntryData> {
    let trimmed = id_or_title.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(Some(found)) = wiki.find_by_title(trimmed).await {
        return Some(found);
    }
    if let Ok(uuid) = uuid::Uuid::parse_str(trimmed)
        && let Ok(found) = wiki.get_entry(uuid).await
    {
        return Some(found);
    }
    None
}

fn resolve_fallback_host_path(default_data_dir: &Path, raw: &str) -> Option<std::path::PathBuf> {
    let stripped = raw
        .strip_prefix("local://")
        .or_else(|| raw.strip_prefix("vfs://"))
        .unwrap_or(raw)
        .trim_start_matches('/');
    if stripped.is_empty() || stripped.split('/').any(|seg| seg == "..") {
        return None;
    }
    let candidate = default_data_dir.join(stripped);
    if candidate.exists() {
        Some(candidate.canonicalize().unwrap_or(candidate))
    } else {
        Some(candidate)
    }
}

pub fn packed_context_to_json(summary: &PackedContextSummary) -> Value {
    json!({
        "wiki_entries_packed": summary.wiki_entries_packed,
        "bib_citekeys_packed": summary.bib_citekeys_packed,
        "file_paths_packed": summary.file_paths_packed,
        "unresolved": summary.unresolved,
        "mcp_hint_included": summary.mcp_hint_included,
    })
}
