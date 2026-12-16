//! Annotation CRUD — notes, highlights, and comments attached to articles.
//!
//! Storage methods are on [`BibCore`] (the actor-owned implementation)
//! and reach callers through the [`BibBase`] handle delegators below.

use crate::LiteratureFiles;
use chrono::Utc;
use turso::{
    Connection, Value,
    transaction::{Transaction, TransactionBehavior},
};

use crate::actor::BibCommand;
use crate::bib_base::{BibBase, BibCore};
use crate::error::{Error, Result};
use crate::types::{Annotation, AnnotationKind};

impl BibCore {
    /// Add an annotation to an article.
    pub async fn add_annotation(
        &self,
        article_id: &str,
        kind: AnnotationKind,
        content: &str,
        page: Option<u32>,
        color: Option<String>,
        rects: Option<Vec<crate::types::AnnotationRect>>,
        attachment_key: Option<&str>,
    ) -> Result<Annotation> {
        self.insert_annotation(AnnotationDraft {
            article_id,
            kind,
            content,
            comment: None,
            tags: Vec::new(),
            page,
            color,
            rects,
            attachment_key,
        })
        .await
    }

    /// Add an agent annotation anchored to a verified quote of the
    /// canonical text.
    ///
    /// There is exactly one record shape: a `highlight` whose `content` is
    /// the verified verbatim quote and whose `comment` is the agent's note.
    /// Notes never exist as standalone rows — they are always attached to
    /// the highlighted passage they explain, so the reader can render the
    /// note under its highlight and the sidebar never shows a floating
    /// remark. The `quote` must exist in the article's extracted full text
    /// (whitespace-folded comparison, everything else exact) — the anchor
    /// is refused otherwise, with a closest-partial-match hint or the list
    /// of ambiguous locations. Articles without extracted full text are
    /// refused: nothing is selectable to attach a note to. On success the
    /// quote's exact byte range is persisted as an anchor proof inside
    /// `rects[0]`. Text files use UTF-16 character offsets; PDFs require
    /// validated page geometry from the matching structured source map.
    pub async fn add_anchored_annotation(
        &self,
        input: AnchoredNoteInput,
    ) -> Result<crate::types::AnchoredAnnotation> {
        use crate::anchor::{
            LineIndex, QuoteLocator, collapse_context, resolve_anchor, utf16_offset,
        };

        if input.quote.trim().is_empty() {
            return Err(Error::Anchor(
                "`quote` is required: copy the passage verbatim from `vfs read`/`grep` \
                 of the article's fulltext_path so the note can anchor to it"
                    .into(),
            ));
        }

        // Canonical text: the extracted full text. There is no abstract
        // fallback — a note must attach to a passage the reader can
        // highlight, and the abstract is not part of the reading surface.
        let attachment_key = match input.attachment_key.clone() {
            Some(key) => Some(key),
            None => crate::zotero_model::attachment_for_article(&self.conn(), &input.article_id)
                .await?
                .map(|attachment| attachment.key),
        };
        let fulltext = match attachment_key.as_deref() {
            Some(key) => self.get_attachment_fulltext(&input.article_id, key).await?,
            None => self.get_fulltext(&input.article_id).await?,
        };
        let canonical = fulltext
            .as_ref()
            .and_then(|ft| ft.text_content.clone())
            .filter(|text| !text.trim().is_empty());
        let text = canonical.ok_or_else(|| {
            Error::Anchor(format!(
                "no extracted full text is stored for '{}'; a note must anchor to a \
                 selectable passage of the article's text — request it with \
                 bib_request_fulltext or upload the file, then retry",
                input.article_id
            ))
        })?;

        // Locate the quote; every refusal tells the agent how to fix its
        // input instead of leaving it guessing.
        let locator = QuoteLocator::new(&text);
        let matches = locator.find_all(input.quote.trim(), MAX_QUOTE_HITS);
        let matched = match matches.len() {
            0 => {
                let hint = locator.longest_prefix_match(input.quote.trim(), MIN_HINT_CHARS);
                return Err(Error::Anchor(not_found_message(&text, hint)));
            }
            1 => matches[0],
            _ if input.near_line.is_none() => {
                return Err(Error::Anchor(ambiguous_message(&text, &matches)));
            }
            _ => {
                let lines = LineIndex::new(&text);
                let near = input.near_line.expect("checked above") as i64;
                *matches
                    .iter()
                    .min_by_key(|matched| {
                        (lines.line_of_byte(matched.start_byte) as i64 - near).abs()
                    })
                    .expect("non-empty")
            }
        };
        let resolved = resolve_anchor("fulltext", &text, matched);

        let note = input
            .note
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .ok_or_else(|| {
                Error::Anchor(
                    "`note` is required: the remark attached to the highlighted \
                     passage — highlight and note are one record, never two"
                        .into(),
                )
            })?;

        // `space:"char"` rects in UTF-16 units render in the GUI text
        // reader; the anchor proof records the verified byte range.
        let utf16_start = utf16_offset(&text, matched.start_byte);
        let utf16_end = utf16_offset(&text, matched.end_byte);
        let mut rects = vec![crate::types::AnnotationRect {
            left: utf16_start as f64,
            top: 0.0,
            width: (utf16_end - utf16_start) as f64,
            height: 0.0,
            space: Some("char".into()),
            text_range: None,
            anchor: Some(crate::types::AnnotationAnchorProof {
                source_hash: resolved.source_hash.clone(),
                quote: resolved.quote.clone(),
                start_byte: matched.start_byte,
                end_byte: matched.end_byte,
            }),
        }];

        let mut page = 1;
        if let Some(ft) = fulltext
            .as_ref()
            .filter(|ft| ft.file_format == bib_types::FileFormat::Pdf)
        {
            let storage = input.pdf_storage.as_ref().ok_or_else(|| Error::Anchor(
                "PDF anchoring failed; annotation aborted: bibliography file storage is unavailable".into()
            ))?;
            let geometry = crate::zotero_extract::anchor_pdf_quote(
                storage,
                &input.article_id,
                attachment_key.as_deref(),
                ft,
                &resolved.quote,
            )
            .await
            .map_err(|error| {
                Error::Anchor(format!(
                    "PDF anchoring failed; annotation aborted (nothing saved): {error}"
                ))
            })?;
            page = geometry.page;
            let proof = rects[0].anchor.clone();
            rects = geometry.rects;
            rects[0].anchor = proof;
        }

        let annotation = self
            .insert_annotation(AnnotationDraft {
                article_id: &input.article_id,
                kind: AnnotationKind::Highlight,
                content: &resolved.quote,
                comment: Some(note),
                tags: input.tags,
                // GUI text-reader annotations are page 1 by convention.
                page: Some(page),
                color: input.color,
                rects: Some(rects),
                attachment_key: attachment_key.as_deref(),
            })
            .await?;
        Ok(crate::types::AnchoredAnnotation {
            annotation,
            anchor: resolved,
        })
    }

    /// Shared insert core for the plain and anchored paths: one
    /// transaction writing the annotation row, its Zotero mirror, and the
    /// search-index bump.
    async fn insert_annotation(&self, draft: AnnotationDraft<'_>) -> Result<Annotation> {
        let id = format!("ann-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let now = Utc::now().to_rfc3339();
        let tags = normalize_tags(draft.tags);
        let rect_json = draft
            .rects
            .as_ref()
            .and_then(|rects| serde_json::to_string(rects).ok());

        let conn = self.write_conn();
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate).await?;
        tx.execute(
            "INSERT INTO annotations (id, article_id, kind, content, page, color, rects, comment, tags, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            turso::params![
                id.clone(),
                draft.article_id,
                draft.kind.as_str(),
                draft.content,
                draft.page.map(|p| p as i64),
                draft.color.clone(),
                rect_json,
                draft.comment.unwrap_or_default(),
                serde_json::to_string(&tags)?,
                now.clone(),
            ],
        )
        .await?;
        let annotation_model = crate::zotero_model::AnnotationSync {
            id: id.clone(),
            article_id: draft.article_id.to_owned(),
            kind: draft.kind,
            content: draft.content.to_owned(),
            page: draft.page,
            color: draft.color.clone(),
            rects: draft.rects.clone(),
            comment: draft.comment.map(str::to_owned),
            created_at: now,
        };
        let item_id =
            crate::zotero_model::sync_annotation_item(&tx, &annotation_model, draft.attachment_key)
                .await?;
        let item_key = crate::zotero_model::item_key(&tx, item_id).await?;
        let attachment_key = match draft.attachment_key {
            Some(key) => Some(key.to_owned()),
            None => crate::zotero_model::annotation_attachment_key(&tx, &id).await?,
        };
        crate::bib_base::sync_search_index(&tx, draft.article_id).await?;
        tx.commit().await?;

        Ok(Annotation {
            id,
            kind: draft.kind,
            content: draft.content.to_owned(),
            comment: draft.comment.unwrap_or_default().to_owned(),
            tags,
            page: draft.page,
            color: draft.color.clone(),
            rects: draft.rects.clone(),
            item_key: Some(item_key),
            attachment_key,
            created_at: Some(Utc::now()),
        })
    }

    /// List all annotations for an article, ordered by creation time.
    pub async fn list_annotations(
        &self,
        article_id: &str,
        attachment_key: Option<&str>,
    ) -> Result<Vec<Annotation>> {
        let conn = self.conn();
        let sql = format!(
            "SELECT A.id, A.kind, A.content, A.page, A.color, A.rects, A.created_at, \
                    MI.key, PI.key, A.comment, A.tags \
             FROM annotations A \
             LEFT JOIN annotationItems MAP ON MAP.annotation_id = A.id \
             LEFT JOIN items MI ON MI.itemID = MAP.itemID \
             LEFT JOIN itemAnnotations IA ON IA.itemID = MAP.itemID \
             LEFT JOIN itemAttachments PA ON PA.itemID = IA.parentItemID \
             LEFT JOIN items PI ON PI.itemID = PA.itemID \
             WHERE A.article_id = ?1 {} \
             ORDER BY A.created_at",
            if attachment_key.is_some() {
                "AND PI.key = ?2"
            } else {
                ""
            }
        );
        let mut rows = conn
            .query(
                &sql,
                turso::params_from_iter(
                    [
                        Some(Value::Text(article_id.to_owned())),
                        attachment_key.map(|key| Value::Text(key.to_owned())),
                    ]
                    .into_iter()
                    .flatten(),
                ),
            )
            .await?;

        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(Annotation {
                id: row.get::<String>(0)?,
                kind: AnnotationKind::from_str(&row.get::<String>(1)?),
                content: row.get::<String>(2)?,
                comment: row.get::<String>(9)?,
                tags: serde_json::from_str(&row.get::<String>(10)?)?,
                page: opt_int(row.get_value(3)?).map(|p| p as u32),
                color: opt_string(row.get_value(4)?),
                rects: opt_string(row.get_value(5)?)
                    .and_then(|value| serde_json::from_str(&value).ok()),
                item_key: opt_string(row.get_value(7)?),
                attachment_key: opt_string(row.get_value(8)?),
                created_at: opt_string(row.get_value(6)?).as_deref().and_then(parse_dt),
            });
        }
        Ok(out)
    }

    /// Update compatibility metadata and Zotero item metadata atomically.
    pub async fn update_annotation(
        &self,
        id: &str,
        patch: crate::types::AnnotationUpdate,
    ) -> Result<Option<Annotation>> {
        let conn = self.write_conn();
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate).await?;
        let outcome: Result<Option<String>> = async {
        let mut rows = tx.query("SELECT article_id FROM annotations WHERE id = ?1", turso::params![id]).await?;
        let Some(row) = rows.next().await? else { return Ok(None); };
        let article_id = row.get::<String>(0)?;
        drop(rows);
        if let Some(comment) = patch.comment {
            tx.execute("UPDATE annotations SET comment = ?2 WHERE id = ?1", turso::params![id, comment.clone()]).await?;
            tx.execute("UPDATE itemAnnotations SET comment = ?2, commentNormalized = ?3 WHERE itemID = (SELECT itemID FROM annotationItems WHERE annotation_id = ?1)", turso::params![id, comment.clone(), comment.to_lowercase()]).await?;
        }
        if let Some(color) = patch.color {
            tx.execute("UPDATE annotations SET color = ?2 WHERE id = ?1", turso::params![id, color.clone()]).await?;
            tx.execute("UPDATE itemAnnotations SET color = ?2 WHERE itemID = (SELECT itemID FROM annotationItems WHERE annotation_id = ?1)", turso::params![id, color]).await?;
        }
        if let Some(tags) = patch.tags {
            let tags: Vec<String> = tags.into_iter().map(|tag| tag.trim().to_owned()).filter(|tag| !tag.is_empty()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
            tx.execute("UPDATE annotations SET tags = ?2 WHERE id = ?1", turso::params![id, serde_json::to_string(&tags)?]).await?;
            tx.execute("DELETE FROM itemTags WHERE itemID = (SELECT itemID FROM annotationItems WHERE annotation_id = ?1)", turso::params![id]).await?;
            for tag in tags {
                let tag_id = crate::zotero_model::tag_id(&tx, &tag).await?;
                tx.execute("INSERT INTO itemTags (itemID, tagID, type) SELECT itemID, ?2, 0 FROM annotationItems WHERE annotation_id = ?1", turso::params![id, tag_id]).await?;
            }
        }
        tx.execute("UPDATE items SET dateModified = ?2, clientDateModified = ?2, version = version + 1 WHERE itemID = (SELECT itemID FROM annotationItems WHERE annotation_id = ?1)", turso::params![id, Utc::now().to_rfc3339()]).await?;
        crate::bib_base::sync_search_index(&tx, &article_id).await?;
        Ok(Some(article_id))
        }.await;
        match outcome {
            Ok(Some(article_id)) => {
                tx.commit().await?;
                Ok(self
                    .list_annotations(&article_id, None)
                    .await?
                    .into_iter()
                    .find(|annotation| annotation.id == id))
            }
            Ok(None) => {
                tx.rollback().await?;
                Ok(None)
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    /// Delete an annotation by ID.
    pub async fn delete_annotation(&self, id: &str) -> Result<()> {
        let conn = self.write_conn();
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate).await?;
        let mut rows = tx
            .query(
                "SELECT article_id FROM annotations WHERE id = ?1",
                turso::params![id],
            )
            .await?;
        let article_id = rows
            .next()
            .await?
            .map(|row| row.get::<String>(0))
            .transpose()?;
        drop(rows);
        if let Some(article_id) = article_id {
            crate::zotero_model::delete_annotation_item(&tx, id).await?;
            tx.execute("DELETE FROM annotations WHERE id = ?1", turso::params![id])
                .await?;
            crate::bib_base::sync_search_index(&tx, &article_id).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Anchored-note helpers
// ---------------------------------------------------------------------------

/// Everything [`BibCore::insert_annotation`] needs in one place.
struct AnnotationDraft<'a> {
    article_id: &'a str,
    kind: AnnotationKind,
    content: &'a str,
    comment: Option<&'a str>,
    tags: Vec<String>,
    page: Option<u32>,
    color: Option<String>,
    rects: Option<Vec<crate::types::AnnotationRect>>,
    attachment_key: Option<&'a str>,
}

/// Input for [`BibCore::add_anchored_annotation`].
pub struct AnchoredNoteInput {
    /// Storage required to validate PDF source geometry before inserting.
    pub pdf_storage: Option<std::sync::Arc<LiteratureFiles>>,
    pub article_id: String,
    /// Verbatim passage from the canonical text the note anchors to.
    pub quote: String,
    /// The agent's annotation body, stored as the highlight's comment.
    pub note: Option<String>,
    /// 1-based line hint used to disambiguate repeated quotes.
    pub near_line: Option<u32>,
    pub color: Option<String>,
    pub tags: Vec<String>,
    pub attachment_key: Option<String>,
}

/// Cap on tracked occurrences of one quote; enough to describe any real
/// ambiguity without unbounded work on degenerate quotes.
const MAX_QUOTE_HITS: usize = 64;

/// Smallest prefix still worth reporting as a partial-match hint.
const MIN_HINT_CHARS: usize = 4;

/// One-time repair for agent notes written by the pre-unification
/// `bib_add_note`: rows whose `content` held the remark body while the
/// anchor proof inside `rects[0]` still held the verified quote — the
/// "floating notes" the reader could not attach to any highlight. Each is
/// re-attached to its quoted passage: `kind` becomes `highlight`,
/// `content` becomes the verified quote, and the remark body moves into
/// `comment`, so the note renders under its highlight like every other
/// annotation. GUI-created remark rows (no anchor proof) and rows that
/// already carry a comment are left untouched, which also makes the
/// migration idempotent.
pub(crate) async fn migrate_floating_notes(conn: &Connection) -> Result<()> {
    let mut rows = conn
        .query(
            "SELECT id, article_id, content, comment, rects FROM annotations \
             WHERE kind IN ('note', 'comment')",
            turso::params![],
        )
        .await?;
    let mut legacy: Vec<(String, String, String, String, Option<String>)> = Vec::new();
    while let Some(row) = rows.next().await? {
        legacy.push((
            row.get::<String>(0)?,
            row.get::<String>(1)?,
            row.get::<String>(2)?,
            row.get::<String>(3)?,
            opt_string(row.get_value(4)?),
        ));
    }
    drop(rows);

    let mut touched: Vec<String> = Vec::new();
    for (id, article_id, content, comment, rects_json) in legacy {
        // Only rows the agent tool wrote carry an anchor proof; the reader's
        // own remark rows have plain char/PDF rects and stay as they are.
        let proof = rects_json
            .as_deref()
            .and_then(|value| serde_json::from_str::<Vec<crate::types::AnnotationRect>>(value).ok())
            .and_then(|rects| rects.into_iter().next())
            .and_then(|rect| rect.anchor)
            .filter(|_| comment.trim().is_empty());
        let Some(proof) = proof else {
            continue;
        };
        let quote = proof.quote;
        conn.execute(
            "UPDATE annotations SET kind = 'highlight', content = ?2, comment = ?3 \
             WHERE id = ?1 AND comment = ''",
            turso::params![id.clone(), quote.clone(), content.clone()],
        )
        .await?;
        // Keep the Zotero mirror consistent: an anchored remark becomes a
        // real highlight item (type 1) whose text is the quote and whose
        // comment is the remark.
        conn.execute(
            "UPDATE itemAnnotations SET type = 1, text = ?2, textNormalized = ?3, \
                    comment = ?4, commentNormalized = ?5 \
             WHERE itemID = (SELECT itemID FROM annotationItems WHERE annotation_id = ?1)",
            turso::params![
                id,
                quote.clone(),
                quote.to_lowercase(),
                content.clone(),
                content.to_lowercase(),
            ],
        )
        .await?;
        touched.push(article_id);
    }
    touched.sort();
    touched.dedup();
    for article_id in touched {
        crate::bib_base::sync_search_index(conn, &article_id).await?;
    }
    Ok(())
}

fn normalize_tags(tags: Vec<String>) -> Vec<String> {
    tags.into_iter()
        .map(|tag| tag.trim().to_owned())
        .filter(|tag| !tag.is_empty())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn not_found_message(text: &str, hint: Option<crate::anchor::Match>) -> String {
    use crate::anchor::{LineIndex, collapse_context};
    let lines = LineIndex::new(text);
    let mut message = "quote not found in the article's fulltext; copy it verbatim from \
         `vfs read`/`grep` of the article's fulltext_path (whitespace may differ, \
         wording may not)"
        .to_string();
    match hint {
        Some(hint) => {
            let line = lines.line_of_byte(hint.start_byte);
            message.push_str(&format!(
                ". The text matching the first words of the quote is at line {line}: \"{}\"",
                collapse_context(text, hint.start_byte, hint.end_byte)
            ));
        }
        None => {
            message.push_str(&format!(
                ". The fulltext has {} lines; re-read the relevant part first",
                lines.line_count()
            ));
        }
    }
    message
}

fn ambiguous_message(text: &str, matches: &[crate::anchor::Match]) -> String {
    use crate::anchor::LineIndex;
    let lines = LineIndex::new(text);
    let shown = matches
        .iter()
        .take(10)
        .map(|matched| format!("line {}", lines.line_of_byte(matched.start_byte)))
        .collect::<Vec<_>>()
        .join(", ");
    let more = if matches.len() > 10 {
        format!(" (and {} more)", matches.len() - 10)
    } else {
        String::new()
    };
    format!(
        "quote matches {} locations — pass `near_line` (the 1-based line of the quote in the \
         text) to disambiguate: {shown}{more}",
        matches.len()
    )
}

// ---------------------------------------------------------------------------
// BibBase — thin handle methods, one command round-trip each
// ---------------------------------------------------------------------------

impl BibBase {
    /// Add an annotation to an article.
    pub async fn add_annotation(
        &self,
        article_id: &str,
        kind: AnnotationKind,
        content: &str,
        page: Option<u32>,
        color: Option<String>,
        rects: Option<Vec<crate::types::AnnotationRect>>,
        attachment_key: Option<&str>,
    ) -> Result<Annotation> {
        self.call(|reply| BibCommand::AddAnnotation {
            article_id: article_id.to_owned(),
            kind,
            content: content.to_owned(),
            page,
            color,
            rects,
            attachment_key: attachment_key.map(str::to_owned),
            reply,
        })
        .await
    }

    /// Add an agent annotation anchored to a verified quote of the
    /// canonical text.
    pub async fn add_anchored_annotation(
        &self,
        input: AnchoredNoteInput,
    ) -> Result<crate::types::AnchoredAnnotation> {
        self.call(|reply| BibCommand::AddAnchoredAnnotation { input, reply })
            .await
    }

    /// List all annotations for an article, ordered by creation time.
    pub async fn list_annotations(
        &self,
        article_id: &str,
        attachment_key: Option<&str>,
    ) -> Result<Vec<Annotation>> {
        self.call(|reply| BibCommand::ListAnnotations {
            article_id: article_id.to_owned(),
            attachment_key: attachment_key.map(str::to_owned),
            reply,
        })
        .await
    }

    pub async fn update_annotation(
        &self,
        id: &str,
        patch: crate::types::AnnotationUpdate,
    ) -> Result<Option<Annotation>> {
        self.call(|reply| BibCommand::UpdateAnnotation {
            id: id.to_owned(),
            patch,
            reply,
        })
        .await
    }

    /// Delete an annotation by ID.
    pub async fn delete_annotation(&self, id: &str) -> Result<()> {
        self.call(|reply| BibCommand::DeleteAnnotation {
            id: id.to_owned(),
            reply,
        })
        .await
    }
}

fn opt_string(v: Value) -> Option<String> {
    match v {
        Value::Text(s) => Some(s),
        _ => None,
    }
}

fn opt_int(v: Value) -> Option<i64> {
    match v {
        Value::Integer(i) => Some(i),
        _ => None,
    }
}

fn parse_dt(s: &str) -> Option<chrono::DateTime<Utc>> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{AnnotationUpdate, Article, FileFormat, FullText, FullTextSource};

    #[tokio::test]
    async fn metadata_is_mirrored_into_zotero_items_without_replacing_highlight_text() {
        let core = BibCore::open(":memory:").await.unwrap();
        core.upsert_article(&Article::new("test", "Metadata"))
            .await
            .unwrap();
        core.upsert_fulltext(&FullText {
            article_id: "test".into(),
            attachment_key: None,
            file_path: "vfs:///paper.pdf".into(),
            file_format: FileFormat::Pdf,
            text_content: None,
            source: FullTextSource::UserUpload,
            file_hash: None,
            file_size: None,
            uploaded_at: None,
            extract_status: None,
            text_format: None,
            extracted_by: None,
            extract_error: None,
        })
        .await
        .unwrap();
        let annotation = core
            .add_annotation(
                "test",
                AnnotationKind::Highlight,
                "Original quoted text",
                Some(5),
                Some("yellow".into()),
                None,
                None,
            )
            .await
            .unwrap();
        core.update_annotation(
            &annotation.id,
            AnnotationUpdate {
                comment: Some("Interpretation".into()),
                tags: Some(vec!["brain".into()]),
                color: Some("#ffd400".into()),
            },
        )
        .await
        .unwrap()
        .unwrap();
        let hits = core.search_articles("Interpretation", 10, 0).await.unwrap();
        assert_eq!(hits[0].article_id, "test");
        assert!(hits[0].snippet.contains("Interpretation"));
        assert_eq!(
            core.search_articles("brain", 10, 0).await.unwrap()[0].article_id,
            "test"
        );
        let conn = core.conn();
        let mut rows = conn.query("SELECT IA.text, IA.comment, IA.commentNormalized, IA.color FROM itemAnnotations IA JOIN annotationItems M ON M.itemID = IA.itemID WHERE M.annotation_id = ?1", turso::params![annotation.id.clone()]).await.unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), "Original quoted text");
        assert_eq!(row.get::<String>(1).unwrap(), "Interpretation");
        assert_eq!(row.get::<String>(2).unwrap(), "interpretation");
        assert_eq!(row.get::<String>(3).unwrap(), "#ffd400");
        drop(rows);
        let mut rows = conn.query("SELECT T.name FROM tags T JOIN itemTags IT ON IT.tagID = T.tagID JOIN annotationItems M ON M.itemID = IT.itemID WHERE M.annotation_id = ?1", turso::params![annotation.id]).await.unwrap();
        assert_eq!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "brain"
        );
    }

    #[tokio::test]
    async fn older_annotation_schema_gains_metadata_columns_idempotently() {
        let directory =
            std::env::temp_dir().join(format!("autonomics-annotation-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("library.db");
        {
            let db = turso::Builder::new_local(path.to_str().unwrap())
                .build()
                .await
                .unwrap();
            let conn = db.connect().unwrap();
            conn.execute_batch("CREATE TABLE annotations (id TEXT PRIMARY KEY, article_id TEXT NOT NULL, kind TEXT NOT NULL, content TEXT NOT NULL, page INTEGER, color TEXT, rects TEXT, created_at TEXT);").await.unwrap();
        }
        for _ in 0..2 {
            let core = BibCore::open(path.to_str().unwrap()).await.unwrap();
            let conn = core.conn();
            let mut rows = conn
                .query("SELECT comment, tags FROM annotations", turso::params![])
                .await
                .unwrap();
            assert!(rows.next().await.unwrap().is_none());
        }
        let _ = std::fs::remove_dir_all(directory);
    }

    // -----------------------------------------------------------------------
    // add_anchored_annotation
    // -----------------------------------------------------------------------

    async fn anchored_fixture(text: &str) -> BibCore {
        let core = BibCore::open(":memory:").await.unwrap();
        core.upsert_article(&Article::new("test", "Anchored note"))
            .await
            .unwrap();
        core.upsert_fulltext(&FullText {
            article_id: "test".into(),
            attachment_key: None,
            file_path: "vfs:///paper.txt".into(),
            file_format: FileFormat::Txt,
            text_content: Some(text.into()),
            source: FullTextSource::UserUpload,
            file_hash: None,
            file_size: None,
            uploaded_at: None,
            extract_status: None,
            text_format: None,
            extracted_by: None,
            extract_error: None,
        })
        .await
        .unwrap();
        core
    }

    fn anchored_input(quote: &str, note: &str) -> AnchoredNoteInput {
        AnchoredNoteInput {
            pdf_storage: None,
            article_id: "test".into(),
            quote: quote.into(),
            note: Some(note.into()),
            near_line: None,
            color: None,
            tags: Vec::new(),
            attachment_key: None,
        }
    }

    #[tokio::test]
    async fn anchored_pdf_failure_aborts_without_writing() {
        let core = anchored_fixture("A real quote").await;
        let mut ft = core.get_fulltext("test").await.unwrap().unwrap();
        ft.file_format = FileFormat::Pdf;
        core.upsert_fulltext(&ft).await.unwrap();
        let error = core
            .add_anchored_annotation(anchored_input("A real quote", "note"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("annotation aborted"), "{error}");
        assert!(
            core.list_annotations("test", None)
                .await
                .unwrap()
                .is_empty()
        );
        let mut input = anchored_input("A real quote", "note");
        input.pdf_storage = Some(std::sync::Arc::new(LiteratureFiles::new_temp()));
        let error = core.add_anchored_annotation(input).await.unwrap_err();
        assert!(
            error.to_string().contains("source map unavailable"),
            "{error}"
        );
        assert!(
            core.list_annotations("test", None)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn anchored_pdf_persists_reader_geometry_and_rejects_stale_map() {
        let core = anchored_fixture("A real quote").await;
        let mut ft = core.get_fulltext("test").await.unwrap().unwrap();
        ft.file_format = FileFormat::Pdf;
        core.upsert_fulltext(&ft).await.unwrap();
        let storage = std::sync::Arc::new(LiteratureFiles::new_temp());
        let structure = serde_json::json!({
            "schemaVersion": "1.2.0",
            "metadata": {"processor": {"type": "pdf", "version": 15}, "source": {"hash": "pdf-hash"}},
            "catalog": {"pages": [{"viewRect": [0, 0, 600, 800], "contentRange": [[0], [1]]}]},
            "content": [{"type": "paragraph", "anchor": {"pageRects": [[0, 60, 700, 180, 720]]},
                "content": [{"text": "A real quote"}]}]
        });
        let mut cache = crate::zotero_extract::StructuredCache {
            file_path: ft.file_path.clone(),
            file_hash: ft.file_hash.clone(),
            structure,
        };
        let object = crate::stored_files::structured_object_path("test", None);
        let path = crate::stored_files::literature_address(&object).unwrap();
        storage
            .write_bytes(&path, serde_json::to_vec(&cache).unwrap())
            .await
            .unwrap();
        let mut input = anchored_input("A real quote", "note");
        input.pdf_storage = Some(storage.clone());
        let created = core.add_anchored_annotation(input).await.unwrap();
        let rect = &created.annotation.rects.as_ref().unwrap()[0];
        assert_eq!(created.annotation.page, Some(1));
        assert_eq!(rect.space.as_deref(), Some("pdf"));
        assert_eq!(rect.left, 0.1);
        assert_eq!(rect.width, 0.2);
        assert!(rect.text_range.is_some());
        assert!(rect.anchor.is_some());
        cache.file_path = "replaced.pdf".into();
        storage
            .write_bytes(&path, serde_json::to_vec(&cache).unwrap())
            .await
            .unwrap();
        let mut input = anchored_input("A real quote", "must not save");
        input.pdf_storage = Some(storage);
        let error = core.add_anchored_annotation(input).await.unwrap_err();
        assert!(error.to_string().contains("stale"), "{error}");
        assert_eq!(core.list_annotations("test", None).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn anchored_highlight_verifies_quote_and_records_proof() {
        let text = "前置句。\n方法显著降低了\n死亡率。";
        let core = anchored_fixture(text).await;

        // The quote copied across the line break matches by folding; CJK
        // bytes and code points agree here so the UTF-16 rect is checkable.
        let anchored = core
            .add_anchored_annotation(anchored_input("方法显著降低了 死亡率。", "efficacy signal"))
            .await
            .unwrap();

        // One record, not two: the highlight carries the verified quote as
        // its text and the remark as its comment.
        assert_eq!(anchored.annotation.kind, AnnotationKind::Highlight);
        assert_eq!(anchored.annotation.content, "方法显著降低了\n死亡率。");
        assert_eq!(anchored.annotation.comment, "efficacy signal");
        assert_eq!(anchored.anchor.source, "fulltext");
        assert_eq!(anchored.anchor.quote, "方法显著降低了\n死亡率。");
        assert_eq!(anchored.anchor.line_start, 2);
        assert_eq!(anchored.anchor.line_end, 3);
        assert_eq!(
            &text[anchored.anchor.start_byte..anchored.anchor.end_byte],
            anchored.anchor.quote
        );

        let rect = &anchored.annotation.rects.as_ref().expect("rects")[0];
        assert_eq!(rect.space.as_deref(), Some("char"));
        // "前置句。" is 4 BMP chars + newline → 5 UTF-16 units before the quote.
        assert_eq!(rect.left, 5.0);
        assert_eq!(rect.width, 12.0); // 7 + 4 CJK chars + folded newline, 1 unit each
        let proof = rect.anchor.as_ref().expect("anchor proof");
        assert_eq!(proof.quote, anchored.anchor.quote);
        assert_eq!(proof.start_byte, anchored.anchor.start_byte);
        assert_eq!(proof.end_byte, anchored.anchor.end_byte);
        assert_eq!(proof.source_hash, anchored.anchor.source_hash);

        // The attached remark stays searchable (content + comment + tags are
        // indexed together), and exactly one annotation row exists.
        let hits = core
            .search_articles("efficacy signal", 10, 0)
            .await
            .unwrap();
        assert_eq!(hits[0].article_id, "test");
        let listed = core.list_annotations("test", None).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].kind, AnnotationKind::Highlight);
        assert_eq!(listed[0].content, "方法显著降低了\n死亡率。");
        assert_eq!(listed[0].comment, "efficacy signal");
    }

    #[tokio::test]
    async fn anchored_highlight_stores_verified_text_with_comment() {
        let text = "the treatment reduced mortality overall";
        let core = anchored_fixture(text).await;

        let anchored = core
            .add_anchored_annotation(anchored_input("reduced mortality", "key efficacy finding"))
            .await
            .unwrap();

        // Highlight content is the verified verbatim slice, note → comment.
        assert_eq!(anchored.annotation.content, "reduced mortality");
        assert_eq!(anchored.annotation.comment, "key efficacy finding");

        // Zotero mirror: itemAnnotations.text = quote, comment = the note.
        let conn = core.conn();
        let mut rows = conn
            .query(
                "SELECT IA.text, IA.comment FROM itemAnnotations IA \
                 JOIN annotationItems M ON M.itemID = IA.itemID \
                 WHERE M.annotation_id = ?1",
                turso::params![anchored.annotation.id.clone()],
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), "reduced mortality");
        assert_eq!(row.get::<String>(1).unwrap(), "key efficacy finding");
        drop(rows);
    }

    #[tokio::test]
    async fn anchored_notes_refuse_without_fulltext_and_never_anchor_the_abstract() {
        let core = BibCore::open(":memory:").await.unwrap();
        let mut article = Article::new("test", "Abstract only");
        article.abstract_text = Some("Mortality declined after the intervention began.".into());
        core.upsert_article(&article).await.unwrap();

        // A note must attach to a selectable passage; the abstract is not
        // part of the reading surface, so it is never an anchor source.
        let error = core
            .add_anchored_annotation(anchored_input("Mortality declined", "from the abstract"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no extracted full text"));

        // Neither text nor abstract → the same refusal.
        let bare = BibCore::open(":memory:").await.unwrap();
        bare.upsert_article(&Article::new("bare", "No text"))
            .await
            .unwrap();
        let error = bare
            .add_anchored_annotation(AnchoredNoteInput {
                pdf_storage: None,
                article_id: "bare".into(),
                quote: "anything".into(),
                note: Some("body".into()),
                near_line: None,
                color: None,
                tags: Vec::new(),
                attachment_key: None,
            })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no extracted full text"));
    }

    #[tokio::test]
    async fn anchored_quote_failures_are_actionable() {
        let text = "repeat here\nmiddle line\nrepeat here again";
        let core = anchored_fixture(text).await;

        // Fabricated wording with a real prefix → closest-partial hint.
        let error = core
            .add_anchored_annotation(anchored_input("repeat here midX", "drifted"))
            .await
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("not found"), "{message}");
        assert!(message.contains("first words"), "{message}");
        assert!(message.contains("line 1"), "{message}");

        // Repeated quote without a hint → the ambiguous-locations list.
        let error = core
            .add_anchored_annotation(anchored_input("repeat here", "ambiguous"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("matches 2 locations"));

        // With near_line the nearest occurrence wins.
        let anchored = core
            .add_anchored_annotation(AnchoredNoteInput {
                near_line: Some(3),
                ..anchored_input("repeat here", "disambiguated")
            })
            .await
            .unwrap();
        assert_eq!(anchored.anchor.line_start, 3);
        assert_eq!(anchored.anchor.quote, "repeat here");

        // A highlight without an attached remark is refused: highlight and
        // note are one record.
        let error = core
            .add_anchored_annotation(AnchoredNoteInput {
                note: None,
                ..anchored_input("middle line", "")
            })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("`note` is required"));
    }

    #[tokio::test]
    async fn migration_reattaches_floating_agent_notes_to_their_quotes() {
        let text = "intro line\nthe treatment reduced mortality across cohorts\noutro";
        let core = anchored_fixture(text).await;
        // Establish the Zotero mirror (attachments included) before writing
        // the legacy rows, so their items are attachment-backed annotations.
        core.migrate().await.unwrap();

        // A pre-unification agent note: kind=comment (after the earlier
        // note→comment relabel), remark body in `content`, empty `comment`,
        // and the anchor proof still holding the verified quote.
        let byte_start = text.find("the treatment").unwrap();
        let byte_end = byte_start + "the treatment reduced mortality".len();
        let floating = core
            .add_annotation(
                "test",
                AnnotationKind::Comment,
                "key efficacy finding",
                Some(1),
                Some("yellow".into()),
                Some(vec![crate::types::AnnotationRect {
                    left: 11.0,
                    top: 0.0,
                    width: 31.0,
                    height: 0.0,
                    space: Some("char".into()),
                    text_range: None,
                    anchor: Some(crate::types::AnnotationAnchorProof {
                        source_hash: "abc".into(),
                        quote: "the treatment reduced mortality".into(),
                        start_byte: byte_start,
                        end_byte: byte_end,
                    }),
                }]),
                None,
            )
            .await
            .unwrap();

        // A reader-created remark: anchored to a selection by plain char
        // rects, no anchor proof — must stay untouched.
        let reader_note = core
            .add_annotation(
                "test",
                AnnotationKind::Comment,
                "reader's own remark",
                Some(1),
                None,
                Some(vec![crate::types::AnnotationRect {
                    left: 0.0,
                    top: 0.0,
                    width: 5.0,
                    height: 0.0,
                    space: Some("char".into()),
                    text_range: None,
                    anchor: None,
                }]),
                None,
            )
            .await
            .unwrap();

        crate::annotations::migrate_floating_notes(&core.write_conn())
            .await
            .unwrap();

        let listed = core.list_annotations("test", None).await.unwrap();
        let converted = listed
            .iter()
            .find(|a| a.id == floating.id)
            .expect("floating row survives");
        assert_eq!(converted.kind, AnnotationKind::Highlight);
        assert_eq!(converted.content, "the treatment reduced mortality");
        assert_eq!(converted.comment, "key efficacy finding");
        let untouched = listed
            .iter()
            .find(|a| a.id == reader_note.id)
            .expect("reader remark survives");
        assert_eq!(untouched.kind, AnnotationKind::Comment);
        assert_eq!(untouched.content, "reader's own remark");
        assert_eq!(untouched.comment, "");

        // The Zotero mirror flips to a highlight item carrying both parts.
        let conn = core.conn();
        let mut rows = conn
            .query(
                "SELECT IA.type, IA.text, IA.comment FROM itemAnnotations IA \
                 JOIN annotationItems M ON M.itemID = IA.itemID \
                 WHERE M.annotation_id = ?1",
                turso::params![floating.id.clone()],
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<i64>(0).unwrap(), 1);
        assert_eq!(
            row.get::<String>(1).unwrap(),
            "the treatment reduced mortality"
        );
        assert_eq!(row.get::<String>(2).unwrap(), "key efficacy finding");
        drop(rows);

        // Idempotent: a second pass changes nothing.
        crate::annotations::migrate_floating_notes(&core.write_conn())
            .await
            .unwrap();
        let listed = core.list_annotations("test", None).await.unwrap();
        assert_eq!(listed.len(), 2);
    }
}
