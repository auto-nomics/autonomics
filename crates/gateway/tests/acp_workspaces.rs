//! Integration tests for the ACP workspace REST API: the workspace CRUD, the
//! file panel's reads and light writes, and the boundaries both keep.

#![cfg(unix)]

use std::path::Path;
use std::process::Command;

use eventsource_stream::Eventsource;
use futures::StreamExt;
use gateway::testing::start_mock_gateway;
use reqwest::StatusCode;
use serde_json::{Value, json};

/// A client and its base URL, with `send` that fails the test on an error status.
struct Api {
    http: reqwest::Client,
    base: String,
    auth: String,
}

impl Api {
    fn url(&self, path: &str) -> String {
        format!("{}/api/v1{path}", self.base)
    }

    fn request(&self, method: reqwest::Method, path: impl AsRef<str>) -> reqwest::RequestBuilder {
        self.http
            .request(method, self.url(path.as_ref()))
            .header("Authorization", &self.auth)
    }

    async fn ok(&self, method: reqwest::Method, path: impl AsRef<str>) -> Value {
        let path = path.as_ref().to_owned();
        let response = self.request(method.clone(), &path).send().await.unwrap();
        let status = response.status();
        let body = response.text().await.unwrap();
        assert!(
            status.is_success(),
            "{method} {path} returned {status}: {body}"
        );
        serde_json::from_str(&body).unwrap_or(Value::Null)
    }

    async fn status(&self, method: reqwest::Method, path: impl AsRef<str>) -> (StatusCode, Value) {
        let response = self.request(method, path).send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        (status, body)
    }
}

impl Api {
    async fn upload(
        &self,
        base: &str,
        path: &str,
        body: &'static [u8],
        overwrite: bool,
    ) -> reqwest::Response {
        self.request(
            reqwest::Method::POST,
            format!("{base}/files/upload?path={path}&overwrite={overwrite}"),
        )
        .body(body.to_vec())
        .send()
        .await
        .unwrap()
    }

    async fn rename(&self, base: &str, from: &str, to: &str, overwrite: bool) -> reqwest::Response {
        self.request(reqwest::Method::POST, format!("{base}/files/rename"))
            .json(&json!({ "from": from, "to": to, "overwrite": overwrite }))
            .send()
            .await
            .unwrap()
    }
}

fn data_dir(daemon: &gateway::testing::TestGateway) -> std::path::PathBuf {
    daemon
        .acp
        .workspaces()
        .workspaces_dir()
        .parent()
        .unwrap()
        .to_path_buf()
}

/// Configure a repository enough for commits and worktrees.
fn init_repo(repo: &Path) {
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-C", &repo.display().to_string()])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {:?}", out.stderr);
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "test@example.invalid"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "commit.gpgsign", "false"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workspaces_are_created_listed_and_changed_over_rest() {
    let daemon = start_mock_gateway("unused").await;
    let api = Api {
        http: reqwest::Client::new(),
        base: format!("http://{}", daemon.addr),
        auth: format!("Bearer {}", daemon.token),
    };

    let (status, body) = api.status(reqwest::Method::POST, "/acp/workspaces").await;
    // axum answers a JSON route called without a JSON body with 415.
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{body}");

    let ws = api
        .request(reqwest::Method::POST, "/acp/workspaces")
        .json(&json!({ "name": "QC report", "tags": ["dry-run"] }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(ws["kind"], "managed");
    let root = Path::new(ws["root_path"].as_str().unwrap());
    assert_eq!(root, data_dir(&daemon).join("workspaces").join("QC-report"));
    let id = ws["id"].as_str().unwrap().to_owned();

    let listed: Vec<Value> = api
        .ok(reqwest::Method::GET, "/acp/workspaces")
        .await
        .as_array()
        .unwrap()
        .clone();
    let row = listed.iter().find(|w| w["id"] == id).expect("listed");
    assert_eq!(row["session_count"], 0);
    assert_eq!(row["root_path"], ws["root_path"]);

    let updated = api
        .request(reqwest::Method::PATCH, format!("/acp/workspaces/{id}"))
        .json(&json!({ "name": "QC report v2", "pinned": true, "standing_instructions": "Keep notes in work/." }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(updated["name"], "QC report v2");
    assert_eq!(updated["pinned"], true);
    assert_eq!(
        updated["root_path"], ws["root_path"],
        "the directory keeps its name"
    );

    let (status, _) = api
        .status(
            reqwest::Method::GET,
            "/acp/workspaces/00000000-0000-0000-0000-000000000000",
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // An archived workspace leaves the default listing and keeps its files.
    std::fs::write(root.join("outputs").join("plot.png"), "png").unwrap();
    let archived = api
        .request(reqwest::Method::PATCH, format!("/acp/workspaces/{id}"))
        .json(&json!({ "archived": true }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(archived["archived"], true);
    let active: Vec<Value> = api
        .ok(reqwest::Method::GET, "/acp/workspaces")
        .await
        .as_array()
        .unwrap()
        .clone();
    assert!(active.is_empty());
    let all: Vec<Value> = api
        .ok(
            reqwest::Method::GET,
            "/acp/workspaces?include_archived=true",
        )
        .await
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(all.len(), 1);

    // The directory is removed only when asked for.
    let (status, _) = api
        .status(reqwest::Method::DELETE, &format!("/acp/workspaces/{id}"))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(root.join("outputs/plot.png").is_file());
    let (status, _) = api
        .status(reqwest::Method::GET, &format!("/acp/workspaces/{id}"))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_file_panel_reads_writes_and_keeps_to_the_workspace() {
    let daemon = start_mock_gateway("unused").await;
    let api = Api {
        http: reqwest::Client::new(),
        base: format!("http://{}", daemon.addr),
        auth: format!("Bearer {}", daemon.token),
    };
    let ws = api
        .request(reqwest::Method::POST, "/acp/workspaces")
        .json(&json!({ "name": "Project" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let id = ws["id"].as_str().unwrap().to_owned();
    let base = format!("/acp/workspaces/{id}");
    let root = Path::new(ws["root_path"].as_str().unwrap());

    // Read-only mount: a link under inputs/, listed but never writable.
    let raw = tempfile::tempdir().unwrap();
    std::fs::write(raw.path().join("raw.tsv"), "sample\n").unwrap();
    api.request(reqwest::Method::PATCH, &base)
        .json(&json!({ "mounts": [{ "path": raw.path().display().to_string(), "description": "Raw reads" }] }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();

    let files = |path: &str| {
        format!(
            "{base}/files{}",
            if path.is_empty() {
                String::new()
            } else {
                format!("?path={path}")
            }
        )
    };
    let listing: Vec<Value> = api
        .ok(reqwest::Method::GET, &files(""))
        .await
        .as_array()
        .unwrap()
        .clone();
    let writable = |name: &str| {
        listing
            .iter()
            .find(|e| e["path"] == name)
            .unwrap_or_else(|| panic!("{name} is listed: {listing:?}"))
    };
    assert_eq!(writable("inputs")["writable"], false);
    assert_eq!(writable("inputs")["is_dir"], true);
    assert_eq!(writable("outputs")["writable"], true);
    assert_eq!(writable("AUTONOMICS_MANIFEST.json")["writable"], false);
    assert_eq!(writable("work")["writable"], true);

    // Upload, list, download.
    let created = api
        .upload(&base, "outputs/a.txt", b"hello", false)
        .await
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(created["len"], 5);
    assert_eq!(created["writable"], true);
    let refused = api.upload(&base, "outputs/a.txt", b"no", false).await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    assert_eq!(
        refused.json::<Value>().await.unwrap()["code"],
        "already_exists"
    );
    api.upload(&base, "outputs/a.txt", b"replaced", true)
        .await
        .error_for_status()
        .unwrap();
    assert_eq!(
        std::fs::read(root.join("outputs/a.txt")).unwrap(),
        b"replaced"
    );
    api.upload(&base, "outputs/run-1/deep.txt", b"deep", false)
        .await
        .error_for_status()
        .unwrap();

    let matches = api
        .ok(reqwest::Method::GET, &format!("{base}/files?search=RUN-1"))
        .await;
    let matches = matches.as_array().unwrap();
    assert_eq!(matches.len(), 1, "{matches:?}");
    assert_eq!(matches[0]["path"], "outputs/run-1/deep.txt");
    assert_eq!(matches[0]["is_dir"], false);

    let inside: Vec<Value> = api
        .ok(reqwest::Method::GET, &files("outputs"))
        .await
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(inside.len(), 2, "{inside:?}");
    let response = api
        .request(
            reqwest::Method::GET,
            format!("{base}/file?path=outputs%2Fa.txt"),
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        response.headers()["content-type"],
        "text/plain; charset=utf-8"
    );
    assert_eq!(&response.bytes().await.unwrap()[..], b"replaced");

    // Directory operations.
    let (status, _) = api
        .status(reqwest::Method::POST, &format!("{base}/dirs"))
        .await;
    assert_eq!(
        status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "a body is required"
    );
    let made = api
        .request(reqwest::Method::POST, format!("{base}/dirs"))
        .json(&json!({ "path": "outputs/notes" }))
        .send()
        .await
        .unwrap();
    assert_eq!(made.status(), StatusCode::NO_CONTENT);
    assert!(root.join("outputs/notes").is_dir());
    let refused = api
        .request(reqwest::Method::POST, format!("{base}/dirs"))
        .json(&json!({ "path": "inputs/raw" }))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let body: Value = refused.json().await.unwrap();
    assert_eq!(body["code"], "protected_path", "{body}");

    api.rename(
        &base,
        "outputs/run-1/deep.txt",
        "outputs/notes/deep.txt",
        false,
    )
    .await
    .error_for_status()
    .unwrap();
    assert!(root.join("outputs/notes/deep.txt").is_file());
    api.rename(&base, "outputs/a.txt", "outputs/notes/deep.txt", false)
        .await
        .error_for_status()
        .unwrap_err();
    api.request(reqwest::Method::POST, format!("{base}/files/rename"))
        .json(
            &json!({ "from": "outputs/a.txt", "to": "outputs/notes/deep.txt", "overwrite": true }),
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        std::fs::read(root.join("outputs/notes/deep.txt")).unwrap(),
        b"replaced"
    );

    // Saving text is conditional and cannot create a deleted file or edit a protected file.
    let edit = |path: &str, original: &str, text: &str| {
        api.request(reqwest::Method::PUT, format!("{base}/file?path={path}"))
            .json(&json!({ "original": original, "text": text }))
            .send()
    };
    std::fs::write(root.join("work/draft.txt"), "original\r\n").unwrap();
    assert_eq!(
        edit("work/draft.txt", "original\r\n", "saved\r\n")
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    std::fs::write(root.join("work/draft.txt"), "agent's changes").unwrap();
    assert_eq!(
        edit("work/draft.txt", "saved\r\n", "stale draft")
            .await
            .unwrap()
            .status(),
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        std::fs::read_to_string(root.join("work/draft.txt")).unwrap(),
        "agent's changes"
    );
    assert_eq!(
        edit("work/deleted.txt", "", "draft")
            .await
            .unwrap()
            .status(),
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        edit("AUTONOMICS_MANIFEST.json", "", "draft")
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // A non-empty directory needs `recursive`; an empty one does not.
    let (status, body) = api
        .status(
            reqwest::Method::DELETE,
            &format!("{base}/files?path=outputs%2Fnotes"),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "not_empty");
    api.ok(
        reqwest::Method::DELETE,
        &format!("{base}/files?path=outputs%2Frun-1"),
    )
    .await;
    assert!(!root.join("outputs/run-1").exists());
    api.ok(
        reqwest::Method::DELETE,
        &format!("{base}/files?path=outputs%2Fnotes&recursive=true"),
    )
    .await;
    assert!(!root.join("outputs/notes").exists());

    // Protected paths and escapes are refused, each with its own code.
    let expect = |method: reqwest::Method, path: String, status: StatusCode, code: &'static str| {
        let api = &api;
        async move {
            let (got, body) = api.status(method, &path).await;
            assert_eq!(got, status, "{path}: {body}");
            assert_eq!(body["code"], code, "{path}");
        }
    };
    expect(
        reqwest::Method::DELETE,
        format!("{base}/files?path=inputs&recursive=true"),
        StatusCode::FORBIDDEN,
        "protected_path",
    )
    .await;
    expect(
        reqwest::Method::DELETE,
        format!("{base}/files?path=AUTONOMICS_MANIFEST.json"),
        StatusCode::FORBIDDEN,
        "protected_path",
    )
    .await;
    expect(
        reqwest::Method::POST,
        format!("{base}/files/upload?path=inputs%2Fraw.tsv"),
        StatusCode::FORBIDDEN,
        "protected_path",
    )
    .await;
    expect(
        reqwest::Method::POST,
        format!("{base}/files/upload?path=.git%2Fconfig"),
        StatusCode::FORBIDDEN,
        "protected_path",
    )
    .await;
    expect(
        reqwest::Method::POST,
        format!("{base}/files/upload?path=..%2F..%2Fescape.txt"),
        StatusCode::BAD_REQUEST,
        "invalid_path",
    )
    .await;
    expect(
        reqwest::Method::POST,
        format!("{base}/files/upload?path=%2Fetc%2Fpasswd"),
        StatusCode::BAD_REQUEST,
        "invalid_path",
    )
    .await;
    expect(
        reqwest::Method::POST,
        format!("{base}/files/upload?path="),
        StatusCode::BAD_REQUEST,
        "invalid_path",
    )
    .await;
    assert!(raw.path().join("raw.tsv").is_file());
    assert!(!root.join("work").join("escape.txt").exists());

    // A link out of the workspace cannot be written through.
    std::os::unix::fs::symlink(raw.path(), root.join("work").join("escape")).unwrap();
    expect(
        reqwest::Method::POST,
        format!("{base}/files/upload?path=work%2Fescape%2Fnew.tsv"),
        StatusCode::BAD_REQUEST,
        "invalid_path",
    )
    .await;
    assert!(!raw.path().join("new.tsv").exists());

    // Cleaning empties `work/` only.
    api.upload(&base, "work/cache.bin", b"cache", false)
        .await
        .error_for_status()
        .unwrap();
    api.upload(&base, "outputs/keep.txt", b"keep", false)
        .await
        .error_for_status()
        .unwrap();
    api.request(reqwest::Method::POST, format!("{base}/clean"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(std::fs::read_dir(root.join("work")).unwrap().count(), 0);
    assert!(root.join("outputs/keep.txt").is_file());

    // Outputs lists what the deliverables directory holds.
    let outputs = api
        .ok(reqwest::Method::GET, &format!("{base}/outputs"))
        .await;
    assert_eq!(outputs["workspace_id"], id.as_str());
    let entries = outputs["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["rel_path"], "outputs/keep.txt");
    assert_eq!(
        entries[0]["host_path"],
        root.join("outputs/keep.txt").display().to_string()
    );
    assert_eq!(
        entries[0]["sha256"],
        "6ca7ea2feefc88ecb5ed6356ed963f47dc9137f82526fdd25d618ea626d0803f"
    );
    assert_eq!(outputs["truncated"], false);

    daemon.stop().await;
}

/// What the daemon's event stream says about a workspace change.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workspace_changes_are_announced_on_the_event_stream() {
    let daemon = start_mock_gateway("unused").await;
    let api = Api {
        http: reqwest::Client::new(),
        base: format!("http://{}", daemon.addr),
        auth: format!("Bearer {}", daemon.token),
    };
    let stream = api
        .request(reqwest::Method::GET, "/events")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .bytes_stream()
        .eventsource();
    let mut events = stream;

    let ws = api
        .request(reqwest::Method::POST, "/acp/workspaces")
        .json(&json!({ "name": "Watched" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let id = ws["id"].as_str().unwrap().to_owned();

    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let next = tokio::time::timeout_at(deadline, events.next()).await;
        let Ok(Some(Ok(event))) = next else { break };
        if event.event.as_str() == "acp" {
            seen.push(json!({"event": event.event, "kind": event.data}));
        }
        if seen
            .iter()
            .any(|e| e["kind"].to_string().contains("workspace_updated"))
        {
            break;
        }
    }
    assert!(
        seen.iter()
            .any(|e| e["kind"].to_string().contains("workspace_updated")),
        "no workspace_updated event: {seen:?}"
    );
    api.request(reqwest::Method::DELETE, format!("/acp/workspaces/{id}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    daemon.stop().await;
}

/// A worktree is derived from a registered repository over REST and removed
/// with `git worktree remove`, leaving the repository itself untouched.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worktree_is_derived_from_a_registered_repository() {
    let daemon = start_mock_gateway("unused").await;
    let api = Api {
        http: reqwest::Client::new(),
        base: format!("http://{}", daemon.addr),
        auth: format!("Bearer {}", daemon.token),
    };
    let repo = tempfile::tempdir().unwrap();
    init_repo(repo.path());

    let parent = api
        .request(reqwest::Method::POST, "/acp/workspaces")
        .json(&json!({
            "name": "Repo",
            "kind": "local",
            "root_path": repo.path().display().to_string()
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(parent["kind"], "local");

    let git = api
        .ok(
            reqwest::Method::GET,
            &format!("/acp/workspaces/{}/git", parent["id"].as_str().unwrap()),
        )
        .await;
    assert_eq!(git["branch"], "main");
    assert_eq!(git["is_worktree"], false);

    let (status, _) = api
        .status(
            reqwest::Method::POST,
            &format!(
                "/acp/workspaces/{}/worktrees",
                parent["id"].as_str().unwrap()
            ),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "a body is required"
    );
    let made = api
        .request(
            reqwest::Method::POST,
            format!(
                "/acp/workspaces/{}/worktrees",
                parent["id"].as_str().unwrap()
            ),
        )
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        made.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "a branch is required"
    );

    let tree = api
        .request(
            reqwest::Method::POST,
            format!(
                "/acp/workspaces/{}/worktrees",
                parent["id"].as_str().unwrap()
            ),
        )
        .json(&json!({ "branch": "feature/one" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let root = Path::new(tree["root_path"].as_str().unwrap());
    assert_eq!(
        root.parent().unwrap().file_name().unwrap(),
        parent["id"].as_str().unwrap()
    );
    assert!(root.join("README.md").is_file());
    assert_eq!(tree["git_branch"], "feature/one");

    // Git state and a diff are readable through the same API.
    std::fs::write(root.join("README.md"), "hello\nworld\n").unwrap();
    let diff = api
        .ok(
            reqwest::Method::GET,
            &format!(
                "/acp/workspaces/{}/git/diff?path=README.md",
                tree["id"].as_str().unwrap()
            ),
        )
        .await;
    assert_eq!(diff["files"][0]["path"], "README.md");
    assert_eq!(diff["files"][0]["additions"], 1);
    assert!(diff["diff"].as_str().unwrap().contains("+world"));

    // Uncommitted work stops a removal unless it is forced away.
    let (status, _) = api
        .status(
            reqwest::Method::DELETE,
            &format!("/acp/workspaces/{}", tree["id"].as_str().unwrap()),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(root.exists());
    api.request(
        reqwest::Method::DELETE,
        format!(
            "/acp/workspaces/{}?force=true&delete_branch=true",
            tree["id"].as_str().unwrap()
        ),
    )
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap();
    assert!(!root.exists());
    assert!(repo.path().join("README.md").is_file());
    daemon.stop().await;
}

/// The folder browser's listing: subfolders by name, dotfolders only on
/// request, `~` for the home directory, and a typed status for a bad path.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn host_directories_are_listed_for_the_folder_browser() {
    let daemon = start_mock_gateway("unused").await;
    let api = Api {
        http: reqwest::Client::new(),
        base: format!("http://{}", daemon.addr),
        auth: format!("Bearer {}", daemon.token),
    };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("zeta")).unwrap();
    std::fs::create_dir(dir.path().join("alpha")).unwrap();
    std::fs::create_dir(dir.path().join(".hidden")).unwrap();
    std::fs::write(dir.path().join("notes.txt"), "a file, not listed").unwrap();
    let shown = dir.path().canonicalize().unwrap().display().to_string();

    let base = "/acp/host-directories";
    let listed = api
        .request(
            reqwest::Method::GET,
            format!("{base}?path={}", dir.path().display()),
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let names: Vec<&str> = listed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["alpha", "zeta"],
        "folders only, by name, no dotfolders"
    );
    assert_eq!(
        listed["path"], shown,
        "the path comes back with symlinks resolved"
    );
    assert_eq!(
        listed["parent"],
        dir.path().parent().unwrap().display().to_string()
    );
    assert_eq!(listed["truncated"], false);
    let home = std::env::var("HOME").unwrap();
    assert_eq!(
        listed["home"],
        std::path::Path::new(&home)
            .canonicalize()
            .unwrap()
            .display()
            .to_string()
    );

    let with_hidden = api
        .request(
            reqwest::Method::GET,
            format!("{base}?path={}&hidden=true", dir.path().display()),
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(with_hidden["entries"].as_array().unwrap().len(), 3);

    let with_files = api
        .request(
            reqwest::Method::GET,
            format!("{base}?path={}&files=true", dir.path().display()),
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let entries = with_files["entries"].as_array().unwrap();
    let listed: Vec<(&str, bool)> = entries
        .iter()
        .map(|entry| {
            (
                entry["name"].as_str().unwrap(),
                entry["is_dir"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [("alpha", true), ("notes.txt", false), ("zeta", true)],
        "files are included when asked for and flagged as non-folders"
    );

    let (status, _) = api
        .status(
            reqwest::Method::GET,
            &format!("{base}?path={}", dir.path().join("missing").display()),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    daemon.stop().await;
}
