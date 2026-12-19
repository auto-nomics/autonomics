//! End-to-end tests for bundled skill preview and workspace bindings.

use std::path::Path;

use gateway::testing::start_mock_gateway;
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde_json::{Value, json};

async fn successful(request: RequestBuilder) -> Value {
    let response = request.send().await.unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert!(status.is_success(), "{status}: {body}");
    serde_json::from_str(&body).unwrap()
}

async fn has_status(response: Response, expected: StatusCode) {
    let actual = response.status();
    let body = response.text().await.unwrap();
    assert_eq!(actual, expected, "{body}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bundled_skill_preview_bindings_and_rollback() {
    let daemon = start_mock_gateway("unused").await;
    let http = Client::new();
    let base = format!("http://{}/api/v1/acp", daemon.addr);
    let catalog = successful(
        http.get(format!("{base}/skills/system"))
            .bearer_auth(&daemon.token),
    )
    .await;
    let skill = catalog
        .as_array()
        .unwrap()
        .iter()
        .find(|skill| skill["id"] == "autonomics-evidence")
        .unwrap();
    assert!(skill["markdown"].is_null());
    assert!(
        skill["required_tools"]
            .as_array()
            .unwrap()
            .contains(&json!("bib_get_article"))
    );
    let current_version = skill["version"].as_str().unwrap();

    let workspace = successful(
        http.post(format!("{base}/workspaces"))
            .bearer_auth(&daemon.token)
            .json(&json!({"name": "Managed evidence"})),
    )
    .await;
    let workspace_id = workspace["id"].as_str().unwrap();
    let root = Path::new(workspace["root_path"].as_str().unwrap());
    let shared = root.join(".agents/skills/autonomics-evidence/SKILL.md");
    let claude_dir = root.join(".claude/skills/autonomics-evidence");
    let state_url = format!("{base}/workspaces/{workspace_id}/system-skills");

    let mut harness_ids = Vec::new();
    for (name, preset) in [
        ("Codex", "codex"),
        ("Claude", "claude-code"),
        ("Claude (second configuration)", "claude-code"),
    ] {
        let harness = successful(
            http.post(format!("{base}/harnesses"))
                .bearer_auth(&daemon.token)
                .json(&json!({"name": name, "preset": preset, "command": "unused"})),
        )
        .await;
        harness_ids.push(harness["id"].as_str().unwrap().to_owned());
    }
    let [codex, claude, second_claude] = harness_ids.as_slice() else {
        unreachable!()
    };
    let apply = |change: &Value, revision: &Value| {
        let mut change = change.clone();
        change["revision"] = revision.clone();
        http.put(&state_url)
            .bearer_auth(&daemon.token)
            .json(&change)
    };
    let preview = |change: &Value, workspace_id: &str| {
        let mut change = change.clone();
        change["workspace_id"] = json!(workspace_id);
        http.post(format!("{base}/skills/system/preview"))
            .bearer_auth(&daemon.token)
            .json(&change)
    };
    let restore = |harness_ids: Value| {
        json!({
            "skill_id": "autonomics-evidence",
            "harness_ids": harness_ids,
            "action": "rollback",
        })
    };
    let set = |harness_ids: Value, version: Option<&str>| {
        json!({
            "skill_id": "autonomics-evidence",
            "harness_ids": harness_ids,
            "action": "set",
            "version": version,
        })
    };

    let codex_only = set(json!([codex]), Some("1.0.0"));
    let plan = successful(preview(&codex_only, workspace_id)).await;
    assert!(plan["current"]["version"].is_null());
    assert_eq!(plan["conflicts"], json!([]));
    assert_eq!(plan["version"], "1.0.0");
    assert!(
        plan["placements"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |placement| placement["path"] == json!(shared.parent().unwrap())
                    && placement["action"] == "install"
            )
    );
    assert!(!root.join(".agents").exists());
    assert!(!root.join(".claude").exists());

    has_status(
        preview(
            &set(json!(["unknown-harness"]), Some("1.0.0")),
            workspace_id,
        )
        .send()
        .await
        .unwrap(),
        StatusCode::NOT_FOUND,
    )
    .await;
    has_status(
        http.post(format!("{base}/skills/install"))
            .bearer_auth(&daemon.token)
            .json(&json!({
                "source": { "system": {"id": "autonomics-evidence", "version": "1.0.0"} },
                "scope": { "workspace": {"cwd": root} },
                "providers": ["codex"],
            }))
            .send()
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert!(!shared.exists());

    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        let linked = root.join(".agents");
        std::os::unix::fs::symlink(outside.path(), &linked).unwrap();
        let unsafe_parent = successful(preview(&codex_only, workspace_id)).await;
        assert!(!unsafe_parent["conflicts"].as_array().unwrap().is_empty());
        has_status(
            apply(&codex_only, &plan["current"]["revision"])
                .send()
                .await
                .unwrap(),
            StatusCode::CONFLICT,
        )
        .await;
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
        std::fs::remove_file(linked).unwrap();
    }

    let installed = successful(apply(&codex_only, &plan["current"]["revision"])).await;
    assert_eq!(installed["harness_ids"], json!([codex]));
    let original_skill = std::fs::read_to_string(&shared).unwrap();
    assert!(!claude_dir.exists());
    has_status(
        http.post(format!("{base}/skills/uninstall"))
            .bearer_auth(&daemon.token)
            .json(&json!({
                "name": "autonomics-evidence",
                "scope": { "workspace": {"cwd": root} },
                "conflict_resolution": "replace_and_discard_local",
            }))
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT,
    )
    .await;
    assert!(shared.is_file());

    let all_harnesses = set(json!([codex, claude, second_claude]), Some(current_version));
    has_status(
        apply(&all_harnesses, &plan["current"]["revision"])
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(std::fs::read_to_string(&shared).unwrap(), original_skill);

    let user_package = claude_dir.join("SKILL.md");
    std::fs::create_dir_all(&claude_dir).unwrap();
    std::fs::write(&user_package, "user-owned package").unwrap();
    let blocked = successful(preview(&all_harnesses, workspace_id)).await;
    assert!(
        blocked["placements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|placement| {
                placement["path"] == json!(claude_dir) && placement["conflict"].is_string()
            })
    );
    assert!(!blocked["conflicts"].as_array().unwrap().is_empty());
    has_status(
        apply(&all_harnesses, &installed["revision"])
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(std::fs::read_to_string(&shared).unwrap(), original_skill);
    assert_eq!(
        std::fs::read_to_string(user_package).unwrap(),
        "user-owned package"
    );
    std::fs::remove_dir_all(&claude_dir).unwrap();

    let updated = successful(apply(&all_harnesses, &installed["revision"])).await;
    assert_eq!(updated["version"], current_version);
    assert_eq!(updated["previous_version"], "1.0.0");
    assert_ne!(std::fs::read_to_string(&shared).unwrap(), original_skill);
    assert!(claude_dir.join("SKILL.md").is_file());

    let rollback = restore(json!([codex, claude, second_claude]));
    let rollback_plan = successful(preview(&rollback, workspace_id)).await;
    assert_eq!(rollback_plan["version"], "1.0.0");
    assert_eq!(rollback_plan["current"], updated);
    let restored = successful(apply(&rollback, &updated["revision"])).await;
    assert_eq!(restored["version"], "1.0.0");
    assert!(restored["previous_version"].is_null());
    assert_eq!(std::fs::read_to_string(&shared).unwrap(), original_skill);

    let without_first_claude = set(json!([codex, second_claude]), None);
    let two_bindings = successful(apply(&without_first_claude, &restored["revision"])).await;
    assert!(claude_dir.join("SKILL.md").is_file());
    let retained = two_bindings["harness_ids"].as_array().unwrap();
    assert_eq!(retained.len(), 2);
    assert!(retained.contains(&json!(second_claude)));
    assert!(!retained.contains(&json!(claude)));

    let codex_current = set(json!([codex]), None);
    let one_binding = successful(apply(&codex_current, &two_bindings["revision"])).await;
    assert_eq!(one_binding["harness_ids"], json!([codex]));
    assert!(shared.is_file());
    assert!(std::fs::symlink_metadata(&claude_dir).is_err());

    let all_off = set(json!([]), None);
    std::fs::write(&shared, "user edits").unwrap();
    let conflict = successful(preview(&all_off, workspace_id)).await;
    assert!(!conflict["conflicts"].as_array().unwrap().is_empty());
    has_status(
        apply(&all_off, &one_binding["revision"])
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(std::fs::read_to_string(&shared).unwrap(), "user edits");

    std::fs::write(&shared, original_skill).unwrap();
    let uninstalled = successful(apply(&all_off, &one_binding["revision"])).await;
    assert!(uninstalled["version"].is_null());
    assert_eq!(uninstalled["harness_ids"], json!([]));
    assert!(!shared.exists());

    // A stale first-install preview stays stale after the last binding is removed.
    has_status(
        apply(&codex_only, &plan["current"]["revision"])
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT,
    )
    .await;
    assert!(!shared.exists());

    let states = successful(http.get(&state_url).bearer_auth(&daemon.token)).await;
    assert!(states.as_array().unwrap().contains(&uninstalled));
}
