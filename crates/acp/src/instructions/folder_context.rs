//! A workspace folder's context file — Hermes's `.hermes.md`, Gemini's `GEMINI.md`, Kimi's
//! `.kimi-code/AGENTS.md`, ... — through which a harness that builds its system prompt from a file
//! in the folder it runs in takes standing instructions. Ports Orca's
//! `src/main/acp/launch/acp-folder-context-file.ts` (`writeFolderContextFile`,
//! `removeFolderContextFile`, and the compare-and-replace they share). It also uses
//! `realFolderUnderRoot` (`src/main/filesystem/real-folder-under-root.ts`), which is outside the
//! Orca checkout this port was made from: its answer is inferred from its callers, where `'other'`
//! is what makes them refuse to write through a linked folder.

use std::io;
use std::path::{Path, PathBuf};

use super::fs_util::{
    create_dir_all, hard_link_unsupported, is_definitive_absence, read_utf8, remove_force,
    staged_path, storage_error, write_private, write_private_exclusive,
};
use crate::error::Result;

const UPDATE_PASSES: usize = 3;
const BLOCK_START: &str = "<!-- autonomics:begin -->";
const BLOCK_END: &str = "<!-- autonomics:end -->";

/// Orca `header`: the first line of a file Autonomics wrote itself, which marks the whole file
/// as its own.
fn header(agent_name: &str) -> String {
    format!(
        "<!-- Autonomics writes this file for {agent_name} chats in this folder; edits are replaced. -->"
    )
}

/// Whether `character` is whitespace by JavaScript's definition — the `\s` of Orca's two
/// block-marker patterns, and what `trimEnd` removes — which is a little wider than Rust's.
fn is_js_space(character: char) -> bool {
    matches!(
        character,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn trim_end_js(text: &str) -> &str {
    text.trim_end_matches(is_js_space)
}

/// Where the whitespace run at the start of `text` ends, in bytes.
fn skip_js_space(text: &str) -> usize {
    text.chars()
        .take_while(|character| is_js_space(*character))
        .map(char::len_utf8)
        .sum()
}

/// `text` with every `<!--\s*autonomics:(begin|end)\s*-->` taken out (the `replace` at the top
/// of Orca `withOrcaText`), so the instructions themselves cannot open or close a block in the
/// file they go into.
fn strip_block_markers(text: &str) -> String {
    const OPEN: &str = "<!--";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(OPEN) {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        match block_marker_len(&from[OPEN.len()..]) {
            Some(len) => rest = &from[OPEN.len() + len..],
            None => {
                out.push_str(OPEN);
                rest = &from[OPEN.len()..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The length of `autonomics:(begin|end)` with the whitespace and `-->` around it.
fn block_marker_len(text: &str) -> Option<usize> {
    let keyword_at = skip_js_space(text);
    let keyword = ["autonomics:begin", "autonomics:end"]
        .into_iter()
        .find_map(|keyword| {
            text[keyword_at..]
                .starts_with(keyword)
                .then_some(keyword.len())
        })?;
    let close_at = keyword_at + keyword + skip_js_space(&text[keyword_at + keyword..]);
    text[close_at..]
        .starts_with("-->")
        .then_some(close_at + "-->".len())
}

/// A block marker alone on its line: `^<!-- autonomics:(begin|end) -->\r?$`.
struct Mark {
    at: usize,
    len: usize,
    begin: bool,
}

/// The markers alone on their lines, in order, as Orca `orcaBlockRange`'s `matchAll` finds them.
/// Only markers alone on their lines count, so text that quotes them is left alone.
fn marks(text: &str) -> Vec<Mark> {
    let mut marks = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let without_newline = line.strip_suffix('\n').unwrap_or(line);
        let body = without_newline
            .strip_suffix('\r')
            .unwrap_or(without_newline);
        if body == BLOCK_START || body == BLOCK_END {
            marks.push(Mark {
                at,
                // Like the match, the range runs over the `\r` of a CRLF line, not its `\n`.
                len: body.len() + usize::from(body.len() != without_newline.len()),
                begin: body == BLOCK_START,
            });
        }
        at += line.len();
    }
    marks
}

/// Orca `orcaBlockRange`: the last complete block. The last begin that is followed by an end
/// wins, so a stray one the user wrote earlier cannot swallow their text.
fn block_range(text: &str) -> Option<std::ops::Range<usize>> {
    let marks = marks(text);
    let start =
        marks.iter().enumerate().rev().find(|(index, mark)| {
            mark.begin && marks.get(index + 1).is_some_and(|next| !next.begin)
        })?;
    let end = &marks[start.0 + 1];
    Some(start.1.at..end.at + end.len)
}

/// Autonomics's own file is replaced whole; a file the user wrote keeps their text and gets
/// Autonomics's block. Ports Orca `withOrcaText`.
fn with_text(existing: Option<&str>, raw_text: &str, agent_name: &str) -> String {
    let text = strip_block_markers(raw_text);
    let header = header(agent_name);
    let Some(existing) = existing else {
        return format!("{header}\n\n{text}\n");
    };
    if existing.starts_with(&header) {
        return format!("{header}\n\n{text}\n");
    }
    let block = format!("{BLOCK_START}\n{text}\n{BLOCK_END}");
    match block_range(existing) {
        Some(range) => format!(
            "{}{block}{}",
            &existing[..range.start],
            &existing[range.end..]
        ),
        None => format!("{}\n\n{block}\n", trim_end_js(existing)),
    }
}

/// Autonomics's own file goes whole (`Some(None)`). From a file the user wrote only its block
/// goes, with the line break after it and the one blank line Autonomics put before it, so the
/// user's bytes stay; with no block there is nothing to do (`None`). Ports Orca
/// `withoutOrcaText`.
fn without_text(existing: &str, agent_name: &str) -> Option<Option<String>> {
    if existing.starts_with(&header(agent_name)) {
        return Some(None);
    }
    let range = block_range(existing)?;
    let mut start = range.start;
    let after_block = &existing[range.end..];
    let line_break = if after_block.starts_with("\r\n") {
        2
    } else if after_block.starts_with('\n') {
        1
    } else {
        0
    };
    let end = range.end + line_break;
    let before = &existing[..start];
    // The blank line Autonomics put before the block: a line end that follows a line end.
    let blank_before = before
        .strip_suffix("\r\n")
        .or_else(|| before.strip_suffix('\n'))
        .filter(|head| head.is_empty() || head.ends_with('\n'))
        .map(|head| before.len() - head.len());
    let blank_after = after_block[line_break..].starts_with('\n');
    if let Some(blank) = blank_before
        && (end == existing.len() || blank_after)
    {
        start -= blank;
    }
    Some(Some(format!("{}{}", &existing[..start], &existing[end..])))
}

/// What a read of the target found. `Absent` is Orca's `null`; `Leave` is its `undefined`, a
/// file to leave alone.
#[derive(Debug, PartialEq, Eq)]
enum Current {
    Absent,
    Text(String),
    Leave,
}

impl Current {
    fn read(text: Option<String>) -> Self {
        text.map(Current::Text).unwrap_or(Current::Leave)
    }

    fn expected(text: Option<&str>) -> Self {
        text.map(|text| Current::Text(text.to_owned()))
            .unwrap_or(Current::Absent)
    }
}

/// `(await readIfPresent(target)) === expected`: two absences are the same, so are two equal
/// texts, and a file to leave alone is never unchanged.
fn unchanged(found: &Current, expected: &Current) -> bool {
    match (found, expected) {
        (Current::Absent, Current::Absent) => true,
        (Current::Text(found), Current::Text(expected)) => found == expected,
        _ => false,
    }
}

/// Orca `readIfPresent`: `Absent` when the path is not there, `Leave` for bytes that are not
/// UTF-8, any other failure reported.
fn read_if_present(path: &Path) -> io::Result<Current> {
    match read_utf8(path) {
        Ok(text) => Ok(Current::read(text)),
        Err(error) if is_definitive_absence(&error) => Ok(Current::Absent),
        Err(error) => Err(error),
    }
}

/// Orca `replaceWhileUnchanged`: puts `next(current)` in place of `target` only while the file
/// still holds the text it was made from, so a save landing meanwhile is never replaced; the next
/// pass starts from that save. `read` gives `Absent` for no file and `Leave` for a file to leave
/// alone; `next` gives `None` when there is nothing to change. Returns whether anything was put
/// in place.
async fn replace_while_unchanged<F, N>(target: &Path, read: F, next: N) -> Result<bool>
where
    F: Fn() -> io::Result<Current> + Send + 'static,
    N: Fn(Option<&str>) -> Option<Option<String>> + Send + 'static,
{
    let target = target.to_path_buf();
    let worker_target = target.clone();
    tokio::task::spawn_blocking(move || {
        for _ in 0..UPDATE_PASSES {
            let current = match read()? {
                Current::Leave => return Ok(false),
                Current::Absent => None,
                Current::Text(text) => Some(text),
            };
            // Rewritten even when equal, so a file made readable by others again goes back to 0600.
            let Some(content) = next(current.as_deref()) else {
                return Ok(false);
            };
            if publish_if_unchanged(&worker_target, current.as_deref(), content.as_deref())? {
                return Ok(true);
            }
        }
        Ok(false)
    })
    .await
    .map_err(|error| storage_error(io::Error::other(error), &target))?
    .map_err(|error| storage_error(error, &target))
}

/// False, changing nothing, when `target` no longer holds `expected`. The file never goes missing
/// meanwhile, so no other writer mistakes it for absent; only a save landing between the last
/// compare and the rename or removal is still replaced, as neither Node nor Rust has a
/// compare-and-swap. Ports Orca `publishIfUnchanged`.
fn publish_if_unchanged(
    target: &Path,
    expected: Option<&str>,
    content: Option<&str>,
) -> io::Result<bool> {
    let expected = Current::expected(expected);
    match content {
        None => {
            if !unchanged(&read_if_present(target)?, &expected) {
                return Ok(false);
            }
            remove_force(target)?;
            Ok(true)
        }
        Some(content) => {
            let staged = staged_path(target);
            let result =
                write_private(&staged, content.as_bytes()).and_then(|()| match &expected {
                    Current::Absent => create_from(&staged, target),
                    expected => {
                        if !unchanged(&read_if_present(target)?, expected) {
                            return Ok(false);
                        }
                        std::fs::rename(&staged, target)?;
                        Ok(true)
                    }
                });
            let _ = std::fs::remove_file(&staged);
            result
        }
    }
}

/// Links `staged` in as `target` only when no file took that name first. Ports Orca `createFrom`.
fn create_from(staged: &Path, target: &Path) -> io::Result<bool> {
    match std::fs::hard_link(staged, target) {
        Ok(()) => return Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(error) if !hard_link_unsupported(&error) => return Err(error),
        // This filesystem cannot hard-link, as some on Windows cannot.
        Err(_) => {}
    }
    let bytes = std::fs::read(staged)?;
    match write_private_exclusive(target, &bytes) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

/// The folders on the way to a context file, as Orca `writeFolderContextFile` lists them:
/// `dirname(path)` without empty or `.` segments.
fn folder_segments(path: &str) -> Vec<&str> {
    let (dir, _) = path.rsplit_once('/').unwrap_or((".", path));
    dir.split(['/', '\\'])
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum FolderState {
    /// Every folder is a real one under the root.
    Real,
    /// One is missing, which a write then makes.
    Missing,
    /// One is a link, or not a folder.
    Other,
}

/// Orca `realFolderUnderRoot` (inferred): whether the folders `segments` name under the root are
/// its own real folders.
fn folder_under_root(root: &Path, segments: &[&str]) -> FolderState {
    let mut current = root.to_path_buf();
    for segment in segments {
        current.push(segment);
        match std::fs::symlink_metadata(&current) {
            Err(_) => return FolderState::Missing,
            Ok(info) if info.file_type().is_symlink() || !info.is_dir() => {
                return FolderState::Other;
            }
            Ok(_) => {}
        }
    }
    FolderState::Real
}

/// The folder `cwd` really is: itself when it cannot be resolved.
fn real_cwd(cwd: &Path) -> PathBuf {
    std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf())
}

/// Writes Autonomics's text into `cwd`'s `path` whole, so the agent never reads a half-written
/// file. A symlink on the way, or a file that cannot be read as UTF-8, stays untouched. The
/// result is readable only by this host's user, a file the user wrote included, since it now
/// carries the agent's instructions. An inheritable ACL the user set on the folder still applies
/// on top of that. Returns the target and whether the text was put there. Ports Orca
/// `writeFolderContextFile`.
pub async fn write_folder_context_file(
    cwd: &Path,
    path: &str,
    agent_name: &str,
    text: &str,
) -> Result<(PathBuf, bool)> {
    let real_cwd = real_cwd(cwd);
    let target = real_cwd.join(path);
    // A linked folder on the way would carry the agent's instructions somewhere else.
    if folder_under_root(&real_cwd, &folder_segments(path)) == FolderState::Other {
        return Ok((target, false));
    }
    let read_target = target.clone();
    let text = text.to_owned();
    let agent_name = agent_name.to_owned();
    let written = replace_while_unchanged(
        &target,
        move || {
            match std::fs::symlink_metadata(&read_target) {
                Ok(info) => {
                    // A link may point outside the folder or into a tracked file, so it is left as
                    // the user's.
                    if info.file_type().is_symlink() {
                        return Ok(Current::Leave);
                    }
                    Ok(Current::read(read_utf8(&read_target)?))
                }
                Err(_) => {
                    if let Some(parent) = read_target
                        .parent()
                        .filter(|parent| !parent.as_os_str().is_empty())
                    {
                        create_dir_all(parent)?;
                    }
                    Ok(Current::Absent)
                }
            }
        },
        move |existing| Some(Some(with_text(existing, &text, &agent_name))),
    )
    .await?;
    Ok((target, written))
}

/// Takes Autonomics's text back out of `cwd`'s `path`: deletes a file Autonomics wrote for
/// `agent_name`, or removes only its block from a file the user wrote. A symlink, or a file that
/// cannot be read as UTF-8, stays. Ports Orca `removeFolderContextFile`.
pub async fn remove_folder_context_file(cwd: &Path, path: &str, agent_name: &str) -> Result<()> {
    let target = real_cwd(cwd).join(path);
    let read_target = target.clone();
    let agent_name = agent_name.to_owned();
    replace_while_unchanged(
        &target,
        move || {
            let Ok(info) = std::fs::symlink_metadata(&read_target) else {
                return Ok(Current::Leave);
            };
            Ok(if info.is_file() {
                Current::read(read_utf8(&read_target)?)
            } else {
                Current::Leave
            })
        },
        move |existing| without_text(existing?, &agent_name),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const HERMES: &str = ".hermes.md";
    const HEADER: &str =
        "<!-- Autonomics writes this file for Hermes chats in this folder; edits are replaced. -->";

    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn names_of(path: &Path) -> Vec<OsString> {
        std::fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect()
    }

    async fn write_hermes(cwd: &Path, text: &str) -> String {
        let (_, written) = write_folder_context_file(cwd, HERMES, "Hermes", text)
            .await
            .unwrap();
        assert!(written);
        std::fs::read_to_string(cwd.join(HERMES)).unwrap()
    }

    #[test]
    fn block_ranges_take_the_last_complete_block() {
        let text = "intro\n<!-- autonomics:begin -->\nKEEP\n<!-- autonomics:end -->\n<!-- autonomics:begin -->\nold\n<!-- autonomics:end -->\n";
        let range = block_range(text).unwrap();
        assert_eq!(
            &text[range.clone()],
            "<!-- autonomics:begin -->\nold\n<!-- autonomics:end -->"
        );
        assert_eq!(range.start, text.rfind(BLOCK_START).unwrap());
        // A stray begin or end alone is no block, and quoted markers do not count.
        assert_eq!(block_range("a\n<!-- autonomics:begin -->\n"), None);
        assert_eq!(block_range("a\n<!-- autonomics:end -->\n"), None);
        assert_eq!(
            block_range("see <!-- autonomics:begin --> in a line\n"),
            None
        );
        assert_eq!(
            block_range("  <!-- autonomics:begin -->\n  <!-- autonomics:end -->"),
            None
        );
        assert_eq!(
            block_range("<!-- autonomics:begin --> <!-- autonomics:end -->"),
            None
        );
        // The last begin that is followed by an end wins.
        let stray = "a\n<!-- autonomics:begin -->\nb\n<!-- autonomics:begin -->\nc\n<!-- autonomics:end -->\nd";
        assert_eq!(
            &stray[block_range(stray).unwrap()],
            "<!-- autonomics:begin -->\nc\n<!-- autonomics:end -->"
        );
        // CRLF: the range runs over the end marker's `\r`, not its `\n`.
        let crlf = "intro\r\n<!-- autonomics:begin -->\r\nold\r\n<!-- autonomics:end -->\r\nafter";
        let range = block_range(crlf).unwrap();
        assert_eq!(
            &crlf[range.clone()],
            "<!-- autonomics:begin -->\r\nold\r\n<!-- autonomics:end -->\r"
        );
    }

    #[test]
    fn the_texts_own_block_markers_are_stripped() {
        // Orca's markers are not Autonomics's.
        assert_eq!(
            strip_block_markers("a <!-- orca:begin --> b"),
            "a <!-- orca:begin --> b"
        );
        assert_eq!(
            strip_block_markers("a<!--\n autonomics:begin \t-->b<!--autonomics:end-->c"),
            "abc"
        );
        assert_eq!(
            strip_block_markers("<!-- autonomics:beginx-->"),
            "<!-- autonomics:beginx-->"
        );
        assert_eq!(strip_block_markers("<!--<!-- autonomics:end -->"), "<!--");
        assert_eq!(trim_end_js("a \u{a0}\r\n\u{feff}"), "a");
    }

    #[tokio::test]
    async fn a_user_written_file_keeps_their_text_and_refreshes_only_the_block() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HERMES);
        std::fs::write(&path, "My own rules.\n").unwrap();
        let first = write_hermes(dir.path(), "first text").await;
        assert_eq!(
            first,
            "My own rules.\n\n<!-- autonomics:begin -->\nfirst text\n<!-- autonomics:end -->\n"
        );
        let second = write_hermes(dir.path(), "second text").await;
        assert!(second.starts_with("My own rules."));
        assert!(second.contains("second text") && !second.contains("first text"));
        // Only the one file is there: no staged leftover.
        assert_eq!(names_of(dir.path()), vec![OsString::from(HERMES)]);
    }

    #[tokio::test]
    async fn a_file_autonomics_wrote_is_replaced_whole() {
        let dir = tempfile::tempdir().unwrap();
        let first = write_hermes(dir.path(), "first text").await;
        assert_eq!(first, format!("{HEADER}\n\nfirst text\n"));
        let second = write_hermes(dir.path(), "second text").await;
        assert_eq!(second, format!("{HEADER}\n\nsecond text\n"));
        // An edit to a file Autonomics wrote is replaced, as its first line says.
        std::fs::write(dir.path().join(HERMES), format!("{HEADER}\n\nmy edit\n")).unwrap();
        assert_eq!(
            write_hermes(dir.path(), "third").await,
            format!("{HEADER}\n\nthird\n")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_that_carries_the_text_is_private_whatever_it_was() {
        let contents = [
            "My own rules.\n".to_string(),
            format!("{HEADER}\n\nold\n"),
            format!("{HEADER}\n\nprivate text\n"),
        ];
        for content in contents {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(HERMES);
            std::fs::write(&path, content).unwrap();
            let mut permissions = std::fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o644);
            std::fs::set_permissions(&path, permissions).unwrap();
            let written = write_hermes(dir.path(), "private text").await;
            assert!(written.contains("private text"), "{written}");
            // Rewritten even when equal, so a file made readable by others again goes back to 0600.
            assert_eq!(mode_of(&path), 0o600);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn links_and_their_targets_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("AGENTS.md");
        std::fs::write(&target, "Important rules.\n").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(HERMES)).unwrap();
        let (path, written) = write_folder_context_file(dir.path(), HERMES, "Hermes", "text")
            .await
            .unwrap();
        assert_eq!(path, dir.path().join(HERMES));
        assert!(!written);
        assert!(
            std::fs::symlink_metadata(dir.path().join(HERMES))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "Important rules.\n"
        );

        // A dangling one too.
        let dangling = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(
            dangling.path().join("missing.md"),
            dangling.path().join(HERMES),
        )
        .unwrap();
        write_folder_context_file(dangling.path(), HERMES, "Hermes", "text")
            .await
            .unwrap();
        assert!(
            std::fs::symlink_metadata(dangling.path().join(HERMES))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nothing_is_written_through_a_linked_folder() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join(".kimi-code")).unwrap();
        let (path, written) =
            write_folder_context_file(dir.path(), ".kimi-code/AGENTS.md", "Kimi", "private text")
                .await
                .unwrap();
        assert_eq!(path, dir.path().join(".kimi-code/AGENTS.md"));
        assert!(!written);
        assert!(names_of(outside.path()).is_empty());

        // A folder that is a file is no way through either.
        std::fs::write(dir.path().join(".cline"), "not a folder").unwrap();
        assert_eq!(
            write_folder_context_file(dir.path(), ".cline/rules/autonomics.md", "Cline", "text")
                .await
                .unwrap(),
            (dir.path().join(".cline/rules/autonomics.md"), false)
        );

        // A missing folder is made, and the file written under it.
        std::fs::remove_file(dir.path().join(".cline")).unwrap();
        assert_eq!(
            write_folder_context_file(dir.path(), ".cline/rules/autonomics.md", "Cline", "text")
                .await
                .unwrap(),
            (dir.path().join(".cline/rules/autonomics.md"), true)
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".cline/rules/autonomics.md")).unwrap(),
            "<!-- Autonomics writes this file for Cline chats in this folder; edits are replaced. -->\n\ntext\n"
        );
        assert_eq!(folder_segments(HERMES), Vec::<&str>::new());
        assert_eq!(
            folder_segments(".cline/rules/autonomics.md"),
            vec![".cline", "rules"]
        );
        assert_eq!(
            folder_under_root(dir.path(), &[".kimi-code"]),
            FolderState::Other
        );
        assert_eq!(
            folder_under_root(dir.path(), &[".cline", "rules"]),
            FolderState::Real
        );
        assert_eq!(
            folder_under_root(dir.path(), &[".cline", "x"]),
            FolderState::Missing
        );
        assert_eq!(folder_under_root(dir.path(), &[]), FolderState::Real);
    }

    #[tokio::test]
    async fn notes_around_stray_markers_survive_crlf_and_later_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HERMES);
        std::fs::write(&path, "intro\r\n<!-- autonomics:begin -->\r\nKEEP ME\r\n").unwrap();
        let first = write_hermes(dir.path(), "first").await;
        assert!(first.contains("KEEP ME"));
        // The stray begin is no block, so Autonomics's went after the user's text, trimmed.
        assert!(
            first.ends_with(
                "KEEP ME\n\n<!-- autonomics:begin -->\nfirst\n<!-- autonomics:end -->\n"
            )
        );
        let second = write_hermes(dir.path(), "second").await;
        assert!(
            second.contains("intro\r\n<!-- autonomics:begin -->\r\nKEEP ME\n\n<!-- autonomics:begin -->\nsecond\n"),
            "{second}"
        );
        assert!(!second.contains("\nfirst\n"));

        std::fs::write(
            &path,
            "intro\n<!-- autonomics:begin -->\nold\n<!-- autonomics:end -->\nKEEP ME\n<!-- autonomics:end -->\n",
        )
        .unwrap();
        let fresh = write_hermes(dir.path(), "fresh").await;
        assert_eq!(
            fresh,
            "intro\n<!-- autonomics:begin -->\nfresh\n<!-- autonomics:end -->\nKEEP ME\n<!-- autonomics:end -->\n"
        );
    }

    #[tokio::test]
    async fn taking_the_text_back_out_keeps_the_users_bytes() {
        let dir = tempfile::tempdir().unwrap();
        // A file Autonomics wrote goes whole.
        let own = dir.path().join("own");
        std::fs::create_dir(&own).unwrap();
        write_folder_context_file(&own, "GEMINI.md", "Gemini", "bot preamble")
            .await
            .unwrap();
        remove_folder_context_file(&own, "GEMINI.md", "Gemini")
            .await
            .unwrap();
        assert!(own.join("GEMINI.md").symlink_metadata().is_err());

        // From a file the user wrote only the block goes.
        let user = dir.path().join("GEMINI.md");
        std::fs::write(&user, "My own rules.\n").unwrap();
        write_folder_context_file(dir.path(), "GEMINI.md", "Gemini", "bot preamble")
            .await
            .unwrap();
        remove_folder_context_file(dir.path(), "GEMINI.md", "Gemini")
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(&user).unwrap(), "My own rules.\n");

        // Every byte around the block stays as the user wrote it.
        std::fs::write(
            &user,
            "# Rules\r\n\n```\n    indented code\n```\n  \n<!-- autonomics:begin -->\nbot preamble\n<!-- autonomics:end -->\n\tmore\n",
        )
        .unwrap();
        remove_folder_context_file(dir.path(), "GEMINI.md", "Gemini")
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&user).unwrap(),
            "# Rules\r\n\n```\n    indented code\n```\n  \n\tmore\n"
        );

        // A file without a block, one that is not UTF-8, and a link are left as they are.
        std::fs::write(&user, "My own rules.\n").unwrap();
        remove_folder_context_file(dir.path(), "GEMINI.md", "Gemini")
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(&user).unwrap(), "My own rules.\n");
        let bytes = b"caf\xe9\n\n<!-- autonomics:begin -->\nbot\n<!-- autonomics:end -->\n";
        std::fs::write(&user, bytes).unwrap();
        remove_folder_context_file(dir.path(), "GEMINI.md", "Gemini")
            .await
            .unwrap();
        assert_eq!(std::fs::read(&user).unwrap(), bytes);
        std::fs::remove_file(&user).unwrap();
        std::os::unix::fs::symlink(dir.path().join("nowhere"), &user).unwrap();
        remove_folder_context_file(dir.path(), "GEMINI.md", "Gemini")
            .await
            .unwrap();
        assert!(
            std::fs::symlink_metadata(&user)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        // A missing folder is no error, and no folder is made for a removal.
        remove_folder_context_file(&dir.path().join("missing"), "GEMINI.md", "Gemini")
            .await
            .unwrap();
        assert!(!dir.path().join("missing").exists());
    }

    #[test]
    fn removal_takes_the_blank_line_autonomics_put_before_the_block() {
        // The block ended the file, so the blank line before it goes with it.
        assert_eq!(
            without_text(
                "user\n\n<!-- autonomics:begin -->\nbot\n<!-- autonomics:end -->\n",
                "Gemini"
            ),
            Some(Some("user\n".to_string()))
        );
        // With a blank line after it too, the user's text is what remains either side.
        assert_eq!(
            without_text(
                "user\n\n<!-- autonomics:begin -->\nbot\n<!-- autonomics:end -->\n\nmore",
                "Gemini"
            ),
            Some(Some("user\n\nmore".to_string()))
        );
        // A block the user pasted in without that blank line leaves their line break alone.
        assert_eq!(
            without_text(
                "user\n<!-- autonomics:begin -->\nbot\n<!-- autonomics:end -->\nmore",
                "Gemini"
            ),
            Some(Some("user\nmore".to_string()))
        );
        // CRLF throughout.
        assert_eq!(
            without_text(
                "user\r\n\r\n<!-- autonomics:begin -->\r\nbot\r\n<!-- autonomics:end -->\r\n",
                "Gemini"
            ),
            Some(Some("user\r\n".to_string()))
        );
        assert_eq!(without_text("no block\n", "Gemini"), None);
        assert_eq!(
            without_text(
                "<!-- Autonomics writes this file for Gemini chats in this folder; edits are replaced. -->\n\nx\n",
                "Gemini"
            ),
            Some(None)
        );
    }

    #[tokio::test]
    async fn a_new_file_is_made_exclusively_and_privately() {
        let dir = tempfile::tempdir().unwrap();
        let (path, written) = write_folder_context_file(dir.path(), HERMES, "Hermes", "text")
            .await
            .unwrap();
        assert_eq!(path, dir.path().join(HERMES));
        assert!(written);
        assert_eq!(mode_of(&path), 0o600);
        assert_eq!(names_of(dir.path()), vec![OsString::from(HERMES)]);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{HEADER}\n\ntext\n")
        );
    }

    #[test]
    fn a_file_to_leave_alone_is_never_unchanged() {
        assert!(unchanged(&Current::Absent, &Current::Absent));
        assert!(!unchanged(&Current::Leave, &Current::Absent));
        assert!(!unchanged(&Current::Leave, &Current::Leave));
        assert!(unchanged(
            &Current::Text("a".into()),
            &Current::Text("a".into())
        ));
        assert!(!unchanged(
            &Current::Text("a".into()),
            &Current::Text("b".into())
        ));
        assert_eq!(Current::expected(None), Current::Absent);
        assert_eq!(Current::read(None), Current::Leave);
    }
}
