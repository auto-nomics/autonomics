//! Library-backed bibliography for LaTeX manuscript compile snapshots.
//!
//! Manuscripts cite articles by the library's stable `citekey`. The entries are
//! looked up here when a snapshot is taken, so a project never stores a copy of
//! the library's metadata.
use bib_types::Article;
use manuscript_core::{
    BIBLIOGRAPHY_FILE, BibReport, CompileSnapshot, ManuscriptStore, Project, bibtex_entries,
    cited_keys, is_legacy_key,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};

use crate::BibBase;

/// The citation key manuscripts used before the library citekey was adopted.
/// Older projects still cite through it, so it stays resolvable.
pub fn legacy_manuscript_key(article_id: &str) -> String {
    format!("ref{:x}", Sha256::digest(article_id.as_bytes()))
}

/// Take a compile snapshot and complete its bibliography from the library.
///
/// Each cited library key gets one derived entry in `references.bib`. The
/// report lists keys that nothing defines and hand-written entries the library
/// replaced; callers decide how to surface both.
pub async fn compile_snapshot(
    store: &ManuscriptStore,
    bib: &BibBase,
    id: &str,
) -> manuscript_core::Result<(CompileSnapshot, BibReport)> {
    compile_snapshot_with_draft(store, bib, id, None).await
}

/// [`compile_snapshot`] with unsaved editor text laid over the stored files.
/// A live preview compiles what is on screen, so citations added in the draft
/// must be resolved and the bibliography derived from the draft as well.
pub async fn compile_snapshot_with_draft(
    store: &ManuscriptStore,
    bib: &BibBase,
    id: &str,
    draft: Option<&std::collections::BTreeMap<String, String>>,
) -> manuscript_core::Result<(CompileSnapshot, BibReport)> {
    let mut snapshot = store.compile_snapshot(id).await?;
    for (path, content) in draft.into_iter().flatten() {
        manuscript_core::validate_path(path)?;
        snapshot
            .files
            .insert(path.clone(), content.as_bytes().to_vec());
        snapshot.source_revisions.entry(path.clone()).or_insert(0);
    }
    let plan = snapshot.bibliography_plan();
    let mut entries = vec![];
    for article in bib.find_by_citekeys(&plan.keys).await.map_err(invalid)? {
        // A stored citekey is the handle the article was found by; fall back to
        // nothing rather than minting a different key the sources never cite.
        if let Some(key) = article.citekey.clone() {
            let entry = crate::export::to_bibtex_with_key(&article, &key);
            entries.push((key, entry));
        }
    }
    if !plan.legacy.is_empty() {
        let ids = store.detail(id).await?.project.article_ids;
        for article_id in &ids {
            let key = legacy_manuscript_key(article_id);
            if !plan.legacy.contains(&key) {
                continue;
            }
            if let Some(article) = bib.get_article(article_id).await.map_err(invalid)? {
                let entry = crate::export::to_bibtex_with_key(&article, &key);
                entries.push((key, entry));
            }
        }
    }
    let report = snapshot.merge_bibliography(&entries);
    Ok((snapshot, report))
}

/// How many distinct citation keys in `project` resolve, without reading assets.
///
/// `library` maps citekeys to article ids ([`BibBase::citekey_map`]); keys that
/// resolve nowhere are not counted.
pub async fn cited_count(
    store: &ManuscriptStore,
    project: &Project,
    library: &HashMap<String, String>,
) -> usize {
    let Ok(detail) = store.detail(&project.id).await else {
        return 0;
    };
    let mut keys = BTreeSet::new();
    let mut defined = BTreeSet::new();
    for file in &detail.files {
        if file.path.ends_with(".tex") {
            keys.extend(cited_keys(&file.content));
        } else if file.path.ends_with(".bib") {
            defined.extend(
                bibtex_entries(&file.content)
                    .into_iter()
                    .map(|(_, _, key)| key),
            );
        }
    }
    keys.into_iter()
        .filter(|key| {
            defined.contains(key)
                || library.contains_key(key)
                || (is_legacy_key(key)
                    && project
                        .article_ids
                        .iter()
                        .any(|id| legacy_manuscript_key(id) == *key))
        })
        .count()
}

/// Convenience wrapper for callers that only need the count for one project.
pub async fn resolve_cited_count(
    store: &ManuscriptStore,
    bib: &BibBase,
    project: &Project,
) -> manuscript_core::Result<usize> {
    let library = library_citekeys(bib).await?;
    Ok(cited_count(store, project, &library).await)
}

/// Citekey → article id for every article in the library.
pub async fn library_citekeys(bib: &BibBase) -> manuscript_core::Result<HashMap<String, String>> {
    Ok(bib
        .citekey_map()
        .await
        .map_err(invalid)?
        .into_iter()
        .collect())
}

fn invalid(error: crate::Error) -> manuscript_core::Error {
    manuscript_core::Error::Invalid(error.to_string())
}

/// The library entry for one article, keyed by its citekey.
pub fn library_entry(article: &Article) -> Option<(String, String)> {
    article.citekey.clone().map(|key| {
        (
            key.clone(),
            crate::export::to_bibtex_with_key(article, &key),
        )
    })
}

/// Project file that receives derived entries; re-exported for callers that
/// build archives from a snapshot.
pub const DERIVED_BIBLIOGRAPHY: &str = BIBLIOGRAPHY_FILE;

/// Citekey completion: articles whose citekey starts with `prefix`.
/// `limit` is capped to keep the response small on every keystroke.
pub async fn search_citekeys(
    bib: &BibBase,
    prefix: &str,
    limit: usize,
) -> manuscript_core::Result<Vec<Article>> {
    Ok(bib
        .search_citekeys(prefix, limit.min(50))
        .await
        .map_err(invalid)?)
}

/// Which of `keys` the library defines. Used to flag unresolved citations
/// before a compile; keys are exact, so empty and duplicate keys are dropped.
pub async fn known_citekeys(
    bib: &BibBase,
    keys: &[String],
) -> manuscript_core::Result<Vec<String>> {
    let mut wanted: BTreeSet<String> = keys.iter().filter(|k| !k.is_empty()).cloned().collect();
    let mut found = vec![];
    for chunk in wanted
        .iter()
        .cloned()
        .collect::<Vec<_>>()
        .chunks(100)
        .map(<[String]>::to_vec)
    {
        for article in bib.find_by_citekeys(&chunk).await.map_err(invalid)? {
            if let Some(key) = article.citekey {
                if wanted.take(&key).is_some() {
                    found.push(key);
                }
            }
        }
    }
    found.sort();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use manuscript_core::BibReport;
    use std::sync::Arc;

    async fn setup() -> (Arc<ManuscriptStore>, Arc<BibBase>, String, Article) {
        let shared = crate::shared::BibShared::open_in_memory().await.unwrap();
        let article = Article::new("paper-1", "A study");
        shared.bib.upsert_article(&article).await.unwrap();
        let article = shared.bib.get_article("paper-1").await.unwrap().unwrap();
        let project = shared.manuscripts.create_project("Paper").await.unwrap();
        let (store, bib) = (shared.manuscripts.clone(), shared.bib.clone());
        (store, bib, project.id, article)
    }

    async fn cite(store: &ManuscriptStore, id: &str, main: &str, bib: &str) {
        store
            .save_file(id, "main.tex", main, 1, "human", "cite")
            .await
            .unwrap();
        store
            .save_file(id, "references.bib", bib, 1, "human", "bib")
            .await
            .unwrap();
    }

    fn text(snapshot: &CompileSnapshot, path: &str) -> String {
        String::from_utf8(snapshot.files[path].clone()).unwrap()
    }

    #[tokio::test]
    async fn library_citekeys_become_bibliography_entries() {
        let (store, bib, id, article) = setup().await;
        let key = article.citekey.clone().unwrap();
        cite(&store, &id, &format!("\\cite{{{key}}}"), "").await;
        let (snapshot, report) = compile_snapshot(&store, &bib, &id).await.unwrap();
        assert!(
            report.unresolved.is_empty() && report.overridden.is_empty(),
            "{report:?}"
        );
        let references = text(&snapshot, "references.bib");
        assert!(
            references.starts_with(&format!("@article{{{key},\n")),
            "{references}"
        );
        assert!(references.contains("title = {A study}"));
        // The project file itself is still empty.
        assert_eq!(store.detail(&id).await.unwrap().files[1].content, "");
        assert_eq!(
            resolve_cited_count(&store, &bib, &store.detail(&id).await.unwrap().project)
                .await
                .unwrap(),
            1
        );
    }

    #[tokio::test]
    async fn unknown_keys_are_reported_and_hand_written_entries_count() {
        let (store, bib, id, article) = setup().await;
        let key = article.citekey.clone().unwrap();
        cite(
            &store,
            &id,
            &format!("\\cite{{{key}, ghost, mine}}"),
            "@misc{mine,\n  note = {mine},\n}\n",
        )
        .await;
        let (snapshot, report) = compile_snapshot(&store, &bib, &id).await.unwrap();
        assert_eq!(report.unresolved, ["ghost"]);
        assert!(snapshot.unresolved_build(&report).is_some());
        let references = text(&snapshot, "references.bib");
        assert!(references.contains("@misc{mine,"));
        let project = store.detail(&id).await.unwrap().project;
        assert_eq!(
            resolve_cited_count(&store, &bib, &project).await.unwrap(),
            2
        );
    }

    #[tokio::test]
    async fn library_entry_wins_over_a_hand_written_entry_with_the_same_key() {
        let (store, bib, id, article) = setup().await;
        let key = article.citekey.clone().unwrap();
        cite(
            &store,
            &id,
            &format!("\\cite{{{key}}}"),
            &format!("@misc{{{key},\n  note = {{edited by hand}},\n}}\n"),
        )
        .await;
        let (snapshot, report) = compile_snapshot(&store, &bib, &id).await.unwrap();
        assert_eq!(report.overridden, [key.clone()]);
        let references = text(&snapshot, "references.bib");
        assert!(!references.contains("edited by hand"));
        assert!(references.contains("title = {A study}"));
    }

    #[tokio::test]
    async fn pre_citekey_manuscript_keys_still_resolve() {
        let (store, bib, id, article) = setup().await;
        let legacy = legacy_manuscript_key("paper-1");
        assert!(is_legacy_key(&legacy));
        store
            .update_project(
                &id,
                manuscript_core::ProjectPatch {
                    article_ids: Some(vec!["paper-1".into()]),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_ne!(article.citekey.as_deref(), Some(legacy.as_str()));
        cite(&store, &id, &format!("\\cite{{{legacy}}}"), "").await;
        let (snapshot, report) = compile_snapshot(&store, &bib, &id).await.unwrap();
        assert!(
            report.unresolved.is_empty() && report.overridden.is_empty(),
            "{report:?}"
        );
        assert!(text(&snapshot, "references.bib").starts_with(&format!("@article{{{legacy},\n")));
    }

    #[tokio::test]
    async fn citekey_search_and_lookup_serve_the_editor() {
        let (_, bib, _, article) = setup().await;
        let key = article.citekey.clone().unwrap();
        assert!(key.starts_with("anonnda"));
        let hits = search_citekeys(&bib, "anon", 20).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "A study");
        assert!(search_citekeys(&bib, "zzz", 20).await.unwrap().is_empty());
        assert!(search_citekeys(&bib, "%", 20).await.unwrap().is_empty());
        let known = known_citekeys(&bib, &[key.clone(), "absent".into(), String::new()])
            .await
            .unwrap();
        assert_eq!(known, [key]);
    }
    #[tokio::test]
    async fn find_by_citekeys_skips_keys_the_library_does_not_have() {
        let (_, bib, _, article) = setup().await;
        let key = article.citekey.clone().unwrap();
        let found = bib
            .find_by_citekeys(&[key.clone(), "absent".into()])
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].citekey.as_deref(), Some(key.as_str()));
        assert_eq!(
            library_citekeys(&bib)
                .await
                .unwrap()
                .get(&key)
                .map(String::as_str),
            Some("paper-1")
        );
    }
}
