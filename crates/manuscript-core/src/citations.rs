//! Citation scanning and bibliography merging for compile snapshots.
//!
//! The bibliography entries that come from the literature library are never
//! stored in the project. A compile snapshot carries the project's own `.bib`
//! files untouched; [`CompileSnapshot::merge_bibliography`] then adds one
//! derived entry per cited library key and reports keys nobody can resolve.
use crate::{Build, CompileSnapshot};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Project file that receives the derived library entries.
pub const BIBLIOGRAPHY_FILE: &str = "references.bib";

/// Outcome of merging library entries into a compile snapshot.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct BibReport {
    /// Cited keys that neither the library nor any project `.bib` file defines.
    pub unresolved: Vec<String>,
    /// Keys defined both in a project `.bib` file and in the library. The
    /// library entry wins, so the hand-written one was dropped from the snapshot.
    pub overridden: Vec<String>,
    /// The sources cite but never ask for a bibliography, so one was added to
    /// the snapshot's main file. Nothing is written to the project.
    pub bibliography_added: bool,
}

/// Argument of the last `\name{...}` in `tex`, or `None` when it is absent.
/// Commented-out commands do not count.
pub fn command_argument(tex: &str, name: &str) -> Option<String> {
    let text = without_comments(tex);
    let command = format!("\\{name}");
    let mut found = None;
    let mut at = 0;
    while let Some(start) = text[at..].find(&command) {
        let start = at + start;
        let after = start + command.len();
        let mut rest = &text[after..];
        if rest.starts_with(char::is_alphabetic) {
            at = after;
            continue;
        }
        rest = rest.trim_start();
        if rest.starts_with('{') {
            if let Some(end) = closing(rest, 0, b'{', b'}') {
                found = Some(rest[1..end].to_owned());
            }
        }
        at = after;
    }
    found
}

/// Keys cited by one LaTeX source, sorted and deduplicated.
///
/// Recognises every `\...cite...` command (`\cite`, `\citep`, `\autocite`,
/// `\nocite`, ...) with optional `*` and up to two `[...]` arguments. Commented
/// text is ignored.
pub fn cited_keys(tex: &str) -> Vec<String> {
    let text = without_comments(tex);
    let bytes = text.as_bytes();
    let mut keys = BTreeSet::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] != b'\\' || !bytes[i + 1].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let start = i + 1;
        let mut end = start;
        while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
            end += 1;
        }
        let name = &text[start..end];
        i = end;
        if !name.to_ascii_lowercase().contains("cite") {
            continue;
        }
        let mut at = skip_ws(bytes, end);
        if bytes.get(at) == Some(&b'*') {
            at = skip_ws(bytes, at + 1);
        }
        for _ in 0..2 {
            if bytes.get(at) == Some(&b'[') {
                match closing(&text, at, b'[', b']') {
                    Some(close) => at = skip_ws(bytes, close + 1),
                    None => break,
                }
            }
        }
        if bytes.get(at) != Some(&b'{') {
            continue;
        }
        let Some(close) = closing(&text, at, b'{', b'}') else {
            continue;
        };
        for key in text[at + 1..close].split(',') {
            let key = key.trim();
            // `\nocite{*}` asks for every entry; it names no key.
            if !key.is_empty() && key != "*" {
                keys.insert(key.to_owned());
            }
        }
        i = close + 1;
    }
    keys.into_iter().collect()
}

/// Manuscripts created before the library citekey was adopted cite articles as
/// `ref<sha256(article id)>`. They stay valid without a migration.
pub fn is_legacy_key(key: &str) -> bool {
    let rest = key.strip_prefix("ref").unwrap_or_default();
    rest.len() == 64 && rest.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Byte ranges and keys of the `@type{key, ...}` entries in a BibTeX file.
pub fn bibtex_entries(bib: &str) -> Vec<(usize, usize, String)> {
    let text = without_comments(bib);
    let bytes = text.as_bytes();
    let mut entries = vec![];
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'@' {
            i += 1;
            continue;
        }
        let line_start = text[..i].rfind('\n').map_or(0, |at| at + 1);
        if !text[line_start..i].trim().is_empty() {
            i += 1;
            continue;
        }
        let start = i;
        let mut at = skip_ws(bytes, i + 1);
        let name_start = at;
        while at < bytes.len() && bytes[at].is_ascii_alphabetic() {
            at += 1;
        }
        // `@string`, `@comment` and `@preamble` are not keyed entries.
        if at == name_start || matches!(&text[name_start..at], "string" | "comment" | "preamble") {
            i = at.max(start + 1);
            continue;
        }
        at = skip_ws(bytes, at);
        let Some(&open) = bytes.get(at) else {
            break;
        };
        let close_char = match open {
            b'{' => b'}',
            b'(' => b')',
            _ => {
                i = at + 1;
                continue;
            }
        };
        let open_at = at;
        at = skip_ws(bytes, at + 1);
        let key_start = at;
        while at < bytes.len()
            && !bytes[at].is_ascii_whitespace()
            && bytes[at] != b','
            && bytes[at] != close_char
        {
            at += 1;
        }
        let key = text[key_start..at].to_owned();
        let Some(close) = closing(&text, open_at, open, close_char) else {
            break;
        };
        let end = close + 1;
        if !key.is_empty() {
            entries.push((start, end, key));
        }
        i = end;
    }
    entries
}

/// Remove the entries whose key is in `keys`. An entry is dropped together with
/// the rest of its line when nothing else follows on it.
pub fn strip_entries(bib: &str, keys: &BTreeSet<String>) -> String {
    let bytes = bib.as_bytes();
    let mut out = String::with_capacity(bib.len());
    let mut kept_from = 0;
    for (start, end, key) in bibtex_entries(bib) {
        if !keys.contains(&key) {
            continue;
        }
        let line_start = bib[..start].rfind('\n').map_or(0, |i| i + 1);
        let mut remove_to = end;
        while remove_to < bytes.len() && (bytes[remove_to] == b' ' || bytes[remove_to] == b'\t') {
            remove_to += 1;
        }
        if bytes.get(remove_to) == Some(&b'\r') {
            remove_to += 1;
        }
        if bytes.get(remove_to) == Some(&b'\n') {
            remove_to += 1;
        }
        out.push_str(&bib[kept_from..line_start]);
        kept_from = remove_to;
    }
    out.push_str(&bib[kept_from..]);
    out
}

/// Which cited keys a compile needs from the library.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BibliographyPlan {
    /// Library citekeys.
    pub keys: Vec<String>,
    /// Pre-citekey manuscript keys, resolved through the project's article list.
    pub legacy: Vec<String>,
}

impl CompileSnapshot {
    pub fn bibliography_plan(&self) -> BibliographyPlan {
        let mut keys = BTreeSet::new();
        for (path, bytes) in &self.files {
            if path.ends_with(".tex") {
                for key in cited_keys(&String::from_utf8_lossy(bytes)) {
                    keys.insert(key);
                }
            }
        }
        let mut plan = BibliographyPlan::default();
        for key in keys {
            if is_legacy_key(&key) {
                plan.legacy.push(key)
            } else {
                plan.keys.push(key)
            }
        }
        plan
    }

    /// Add the library `entries` `(key, BibTeX entry)` to the snapshot's
    /// bibliography. Project `.bib` files keep hand-written entries except
    /// where the library defines the same key.
    pub fn merge_bibliography(&mut self, entries: &[(String, String)]) -> BibReport {
        let mut report = BibReport::default();
        let plan = self.bibliography_plan();
        let mut from_library = BTreeSet::new();
        for (key, entry) in entries {
            if plan.keys.iter().any(|k| k == key) || plan.legacy.iter().any(|k| k == key) {
                from_library.insert(key.clone());
                if entry.is_empty() {
                    from_library.remove(key);
                }
            }
        }
        let mut defined: BTreeSet<String> = from_library.clone();
        let mut bibs: BTreeMap<String, String> = BTreeMap::new();
        for (path, bytes) in &self.files {
            if path.ends_with(".bib") {
                let text = String::from_utf8_lossy(bytes).into_owned();
                for (_, _, key) in bibtex_entries(&text) {
                    if from_library.contains(&key) {
                        report.overridden.push(key.clone());
                    }
                    defined.insert(key);
                }
                bibs.insert(path.clone(), text);
            }
        }
        for key in plan.keys.iter().chain(&plan.legacy) {
            if !defined.contains(key) {
                report.unresolved.push(key.clone());
            }
        }
        // The document names the `.bib` file it reads; fall back to the default.
        let mut target = BIBLIOGRAPHY_FILE.to_owned();
        let mut declares = false;
        let mut has_style = false;
        for (path, bytes) in &self.files {
            if !path.ends_with(".tex") {
                continue;
            }
            let text = String::from_utf8_lossy(bytes);
            if let Some(names) = command_argument(&text, "bibliography") {
                declares = true;
                if let Some(name) = names.split(',').map(str::trim).find(|n| !n.is_empty()) {
                    target = format!("{}.bib", name.strip_suffix(".bib").unwrap_or(name));
                }
            }
            has_style |= command_argument(&text, "bibliographystyle").is_some();
            declares |= text.contains("\\begin{thebibliography}");
        }
        let cites = !plan.keys.is_empty() || !plan.legacy.is_empty();
        if cites && !declares {
            let main = self
                .files
                .get(&self.main_file)
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
            if let Some(main) = main {
                self.files.insert(
                    self.main_file.clone(),
                    add_bibliography(&main, &target, has_style).into_bytes(),
                );
                report.bibliography_added = true;
            }
        }
        if from_library.is_empty() {
            return report;
        }
        let mut bibliography = None;
        for (path, text) in &mut bibs {
            let stripped = strip_entries(text, &from_library);
            *text = stripped;
            if *path == target {
                bibliography = Some(text.clone());
            }
        }
        let mut merged = bibliography.unwrap_or_default();
        for (_, entry) in entries.iter().filter(|(key, _)| from_library.contains(key)) {
            if !merged.is_empty() && !merged.ends_with('\n') {
                merged.push('\n');
            }
            merged.push_str(entry);
            if !entry.ends_with('\n') {
                merged.push('\n');
            }
        }
        self.files.insert(target.clone(), merged.into_bytes());
        self.source_revisions.entry(target).or_insert(0);
        report
    }

    /// Build log entries for a merged bibliography.
    pub fn bibliography_diagnostics(report: &BibReport) -> Vec<serde_json::Value> {
        let mut out = vec![];
        for key in &report.unresolved {
            out.push(serde_json::json!({
                "severity": "error",
                "message": format!("Citation key \"{key}\" is not in the bibliography library or any project .bib file"),
            }));
        }
        if report.bibliography_added {
            out.push(serde_json::json!({
                "severity": "info",
                "message": "The sources cite but declare no bibliography; one was added for this build",
            }));
        }
        for key in &report.overridden {
            out.push(serde_json::json!({
                "severity": "warning",
                "message": format!("Entry \"{key}\" is defined in a project .bib file and in the library; the library entry is used"),
            }));
        }
        out
    }

    /// The failed build to persist when cited keys cannot be resolved.
    pub fn unresolved_build(&self, report: &BibReport) -> Option<Build> {
        if report.unresolved.is_empty() {
            return None;
        }
        Some(Build {
            synctex: false,
            main_file: self.main_file.clone(),
            id: crate::uid(),
            status: "failed".into(),
            log: format!(
                "Compile skipped: {} unresolved citation key(s): {}",
                report.unresolved.len(),
                report.unresolved.join(", ")
            ),
            diagnostics: Self::bibliography_diagnostics(report),
            source_revisions: self.source_revisions.clone(),
            created_at: crate::now(),
        })
    }
}

/// Append a bibliography to a main file that asks for none: before
/// `\end{document}` when there is one, otherwise at the end of the file.
fn add_bibliography(main: &str, bib_file: &str, has_style: bool) -> String {
    let name = bib_file.strip_suffix(".bib").unwrap_or(bib_file);
    let mut commands = String::new();
    if !has_style {
        // Entries arrive in citation order, so list them in that order too.
        commands.push_str("\\bibliographystyle{unsrt}\n");
    }
    commands.push_str(&format!("\\bibliography{{{name}}}\n"));
    let mut out = String::with_capacity(main.len() + commands.len() + 1);
    match main.rfind("\\end{document}") {
        Some(at) => {
            out.push_str(&main[..at]);
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&commands);
            out.push_str(&main[at..]);
        }
        None => {
            out.push_str(main);
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&commands);
        }
    }
    out
}

fn skip_ws(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    at
}

/// Index of the character closing the `open` at `start`.
fn closing(text: &str, start: usize, open: u8, close: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&open) {
        return None;
    }
    let mut depth = 0usize;
    let mut at = start;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 1,
            b if b == open => depth += 1,
            b if b == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// The text with commented-out spans blanked, newlines preserved.
fn without_comments(text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'%' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    bytes[i] = b' ';
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    // Only ASCII bytes were replaced, so the text is still valid UTF-8.
    String::from_utf8(bytes).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_cite_commands_and_ignores_comments() {
        let tex = r"\cite{smith2024a-k3x9} and \citep[p.~4]{jones2023mr, lee2024}.
\Citet*[][see]{choi2020} \parencite{kim} \nocite{*} \citation{zotero}
% \cite{commented} \citep{also-commented}
\cite{} \cite{ , } \nocite{*}";
        assert_eq!(
            cited_keys(tex),
            [
                "choi2020",
                "jones2023mr",
                "kim",
                "lee2024",
                "smith2024a-k3x9",
            ]
        );
    }

    #[test]
    fn recognises_legacy_keys_only_in_the_old_shape() {
        assert!(is_legacy_key(&format!("ref{}", "a".repeat(64))));
        for key in [
            "refabc",
            "ref2024",
            "smith2024a-k3x9",
            &format!("ref{}", "g".repeat(64)),
        ] {
            assert!(!is_legacy_key(key), "{key}");
        }
    }

    #[test]
    fn lists_and_strips_bibtex_entries() {
        let bib = "% @comment{nope,\n  title={x}}\n@article{smith2024,\n  title = {A {B} C},\n}\n\n@book(kim2020,\n  title={K},\n)\n@misc{lee,\n  note = {a, b},\n}\n";
        assert_eq!(
            bibtex_entries(bib)
                .into_iter()
                .map(|(_, _, key)| key)
                .collect::<Vec<_>>(),
            ["smith2024", "kim2020", "lee"]
        );
        let keys = BTreeSet::from(["kim2020".to_owned(), "smith2024".to_owned()]);
        assert_eq!(
            strip_entries(bib, &keys),
            "% @comment{nope,\n  title={x}}\n\n@misc{lee,\n  note = {a, b},\n}\n"
        );
        assert_eq!(strip_entries(bib, &BTreeSet::new()), bib);
    }

    fn snapshot(files: &[(&str, &str)]) -> CompileSnapshot {
        CompileSnapshot {
            main_file: "main.tex".into(),
            files: files
                .iter()
                .map(|(path, text)| ((*path).to_owned(), text.as_bytes().to_vec()))
                .collect(),
            source_revisions: files
                .iter()
                .map(|(path, _)| ((*path).to_owned(), 1))
                .collect(),
        }
    }

    #[test]
    fn plan_splits_library_keys_from_legacy_ones() {
        let legacy = format!("ref{}", "0".repeat(64));
        let mut snap = snapshot(&[
            ("main.tex", "\\input{a}\n\\cite{smith2024a-k3x9}"),
            ("sections/a.tex", &format!("\\cite{{{legacy}}}")),
            ("references.bib", "@misc{smith2024a-k3x9,\n title={Old},\n}"),
        ]);
        let plan = snap.bibliography_plan();
        assert_eq!(plan.keys, ["smith2024a-k3x9"]);
        assert_eq!(plan.legacy, [legacy]);
        snap.merge_bibliography(&[(
            "smith2024a-k3x9".into(),
            "@article{smith2024a-k3x9,\n  title = {New},\n}\n".into(),
        )]);
        assert_eq!(
            snap.files["references.bib"],
            b"@article{smith2024a-k3x9,\n  title = {New},\n}\n"
        );
        assert_eq!(snap.source_revisions["references.bib"], 1);
    }

    #[test]
    fn merge_appends_entries_and_reports_unresolved_keys() {
        let mut snap = snapshot(&[
            ("main.tex", "\\cite{kim2020, lee, ghost}"),
            ("extra.bib", "@misc{lee,\n  note = {hand-written},\n}\n"),
        ]);
        let report = snap.merge_bibliography(&[(
            "kim2020".into(),
            "@book{kim2020,\n  title = {K},\n}\n".into(),
        )]);
        assert_eq!(report.unresolved, ["ghost"]);
        assert!(report.overridden.is_empty());
        assert_eq!(
            snap.files["references.bib"],
            b"@book{kim2020,\n  title = {K},\n}\n"
        );
        assert_eq!(
            snap.files["extra.bib"],
            b"@misc{lee,\n  note = {hand-written},\n}\n"
        );
        let build = snap.unresolved_build(&report).unwrap();
        assert_eq!(build.status, "failed");
        assert!(build.log.contains("ghost"));
        assert_eq!(build.diagnostics[0]["severity"], "error");
    }

    #[test]
    fn library_entry_replaces_a_hand_written_entry_of_the_same_key() {
        let mut snap = snapshot(&[
            ("main.tex", "\\cite{kim2020}"),
            (
                "references.bib",
                "% notes\n@misc{kim2020,\n  note = {hand-written},\n}\n@misc{lee,\n  note = {keep},\n}\n",
            ),
        ]);
        let entry = "@book{kim2020,\n  title = {K},\n}".to_owned();
        let report = snap.merge_bibliography(&[
            ("kim2020".into(), entry.clone()),
            ("absent".into(), "ignored".into()),
        ]);
        assert_eq!(report.overridden, ["kim2020"]);
        assert!(report.unresolved.is_empty());
        assert_eq!(
            String::from_utf8(snap.files["references.bib"].clone()).unwrap(),
            format!("% notes\n@misc{{lee,\n  note = {{keep}},\n}}\n{entry}\n")
        );
        assert!(snap.unresolved_build(&report).is_none());
        assert_eq!(
            CompileSnapshot::bibliography_diagnostics(&report)[1]["severity"],
            "warning"
        );
    }

    #[test]
    fn a_citing_document_without_a_bibliography_gets_one() {
        let entry = "@article{kim2020,\n  title = {K},\n}".to_owned();
        let mut snap = snapshot(&[
            (
                "main.tex",
                "\\begin{document}\n\\cite{kim2020}\\end{document}",
            ),
            ("sections/notes.tex", "none"),
        ]);
        let report = snap.merge_bibliography(&[("kim2020".into(), entry.clone())]);
        assert!(report.bibliography_added);
        assert_eq!(
            String::from_utf8(snap.files["main.tex"].clone()).unwrap(),
            "\\begin{document}\n\\cite{kim2020}\n\\bibliographystyle{unsrt}\n\\bibliography{references}\n\\end{document}",
        );
        assert_eq!(
            snap.files["references.bib"],
            format!("{entry}\n").as_bytes()
        );
        // The stored revision is reported for the main file, not the derived text.
        assert_eq!(snap.source_revisions["main.tex"], 1);
    }

    #[test]
    fn a_declared_bibliography_is_respected() {
        let entry = "@article{kim2020,\n  title = {K},\n}".to_owned();
        let mut declared = snapshot(&[
            (
                "main.tex",
                "\\bibliographystyle{plain}\n\\bibliography{refs.bib, extra}\n\\cite{kim2020}",
            ),
            ("refs.bib", ""),
            ("references.bib", "@misc{other,\n  note = {x},\n}\n"),
        ]);
        let report = declared.merge_bibliography(&[("kim2020".into(), entry.clone())]);
        assert!(!report.bibliography_added);
        assert_eq!(declared.files["refs.bib"], format!("{entry}\n").as_bytes());
        assert!(!declared.files["references.bib"].starts_with(b"@article"));

        // A hand-written reference list is a declaration too.
        let mut manual = snapshot(&[(
            "main.tex",
            "\\cite{kim2020}\\begin{thebibliography}{9}\\end{thebibliography}",
        )]);
        assert!(!manual.merge_bibliography(&[]).bibliography_added);

        // So is an existing style: only the bibliography command is added.
        let mut styled = snapshot(&[("main.tex", "\\bibliographystyle{nature}\\cite{kim2020}")]);
        styled.merge_bibliography(&[]);
        assert_eq!(
            String::from_utf8(styled.files["main.tex"].clone()).unwrap(),
            "\\bibliographystyle{nature}\\cite{kim2020}\n\\bibliography{references}\n",
        );
    }

    #[test]
    fn a_commented_out_bibliography_counts_as_absent() {
        let mut snap = snapshot(&[(
            "main.tex",
            "\\cite{kim2020}\n% \\bibliographystyle{plain}\\bibliography{references}\n",
        )]);
        let report = snap.merge_bibliography(&[]);
        assert!(report.bibliography_added);
        assert_eq!(
            command_argument(
                "\\cite{a}\n% \\bibliography{old}\n\\bibliography{refs}",
                "bibliography"
            )
            .as_deref(),
            Some("refs"),
        );
        assert_eq!(
            command_argument("\\bibliographystyle{plain}", "bibliography"),
            None
        );
    }

    #[test]
    fn nothing_cited_leaves_the_snapshot_untouched() {
        let mut snap = snapshot(&[("main.tex", "No citations here.")]);
        let report = snap.merge_bibliography(&[]);
        assert_eq!(report, BibReport::default());
        assert!(!snap.files.contains_key(BIBLIOGRAPHY_FILE));
        assert!(!snap.source_revisions.contains_key(BIBLIOGRAPHY_FILE));
    }
}
