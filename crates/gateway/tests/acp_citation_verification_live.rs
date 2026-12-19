//! Opt-in browser acceptance test with a real ACP process and isolated research stores.
//!
//! Build the GUI and install Playwright Chromium before running
//! `cargo test --locked -p gateway --test acp_citation_verification_live -- --ignored --nocapture`.

use std::path::Path;
use std::time::Duration;

use gateway::testing::{scripted_text_model_n, start_mock_gateway_with_model};
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};
use tokio::process::Command;

const ENTRY_TITLE: &str = "Ceramic marker recovery fixture";
const MISSING_CITEKEY: &str = "unfiledceramicfixture2026-missing";
const SUPPORT_FRAGMENT: &str = "68%";

async fn response_json(request: RequestBuilder) -> Value {
    let response = request.send().await.expect("fixture request");
    let status = response.status();
    let body = response.text().await.expect("fixture response body");
    assert!(status.is_success(), "{status}: {body}");
    serde_json::from_str(&body).expect("fixture JSON response")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires an authenticated real ACP adapter and Playwright Chromium"]
async fn wiki_citation_verification_with_real_acp() {
    let command =
        std::env::var("AUTONOMICS_LIVE_ACP_COMMAND").unwrap_or_else(|_| "codex-acp".into());
    let preset = std::env::var("AUTONOMICS_LIVE_ACP_PRESET").unwrap_or_else(|_| "codex".into());
    assert!(
        matches!(preset.as_str(), "codex" | "claude-code"),
        "the live citation workflow supports Codex and Claude Code"
    );
    let args: Vec<String> = std::env::var("AUTONOMICS_LIVE_ACP_ARGS").map_or_else(
        |_| Vec::new(),
        |value| {
            serde_json::from_str(&value)
                .expect("AUTONOMICS_LIVE_ACP_ARGS must be a JSON array of strings")
        },
    );
    let daemon =
        start_mock_gateway_with_model(scripted_text_model_n("Unused internal model", 0)).await;
    let origin = format!("http://{}", daemon.addr);
    let base = format!("{origin}/api/v1");
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    let post = |path: &str| {
        client
            .post(format!("{base}{path}"))
            .bearer_auth(&daemon.token)
    };
    let get = |path: &str| {
        client
            .get(format!("{base}{path}"))
            .bearer_auth(&daemon.token)
    };

    let article = response_json(post("/bib/articles").json(&json!({
        "title": "Blue marker recovery in a synthetic ceramic test",
        "authors": ["Fixture Avery"],
        "year": 2026,
        "abstract_text": format!(
            "In an inert ceramic-sample fixture, the blue marker raised recovery from 42% to {SUPPORT_FRAGMENT} after twelve minutes."
        ),
    }))).await;
    let article_id = article["article"]["id"]
        .as_str()
        .expect("created article id");
    let article = response_json(get(&format!("/bib/articles/{article_id}"))).await;
    let valid_citekey = article["article"]["citekey"]
        .as_str()
        .expect("the fixture article has a library citekey");
    response_json(post("/bib/articles").json(&json!({
        "title": "Blue marker recovery in a synthetic ceramic test — follow-up",
        "authors": ["Fixture Drew"],
        "year": 2026,
        "abstract_text": "This fixture measured surface gloss only and did not measure recovery.",
    })))
    .await;
    let entry = response_json(post("/wiki/entries").json(&json!({
        "title": ENTRY_TITLE,
        "content": format!(
            "## Recovery claim\nBlue markers increased recovery after twelve minutes [@{valid_citekey}].\n\n## Durability claim\nA separate durability finding has an unresolved test reference [@{MISSING_CITEKEY}]."
        ),
    }))).await;
    let entry_id = entry["id"].as_str().expect("created Wiki entry id");
    let entry_path = format!("/wiki/entries/{entry_id}");
    let wiki_before = response_json(get(&entry_path)).await;
    let cells_path = format!("{entry_path}/cells");
    let cells_before = response_json(get(&cells_path)).await;
    let attachments_path = format!("{entry_path}/attachments");
    let attachments_before = response_json(get(&attachments_path)).await;
    let bib_before = response_json(get("/bib/articles")).await;

    let harness = response_json(post("/acp/harnesses").json(&json!({
        "name": format!("Live citation verification ({preset})"),
        "preset": preset,
        "command": command,
        "args": args,
    })))
    .await;
    let harness_id = harness["id"].as_str().expect("created harness id");
    let workspace = response_json(post("/acp/workspaces").json(&json!({
        "name": "Live citation verification",
        "default_harness_id": harness_id,
    })))
    .await;
    let workspace_id = workspace["id"].as_str().expect("created workspace id");
    response_json(
        client
            .put(format!(
                "{base}/acp/workspaces/{workspace_id}/system-skills"
            ))
            .bearer_auth(&daemon.token)
            .json(&json!({
                "skill_id": "autonomics-evidence",
                "harness_ids": [harness_id],
                "action": "set",
                "revision": null,
            })),
    )
    .await;

    let gui_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/gui");
    let mut browser = Command::new("node");
    browser
        .current_dir(gui_dir)
        .arg("tests/wiki-citation-verification-live.mjs")
        .env("AUTONOMICS_WIKI_LIVE_GATEWAY", &origin)
        .env("AUTONOMICS_WIKI_LIVE_TOKEN", &daemon.token)
        .env("AUTONOMICS_WIKI_LIVE_ENTRY_ID", entry_id)
        .env("AUTONOMICS_WIKI_LIVE_ENTRY_TITLE", ENTRY_TITLE)
        .env("AUTONOMICS_WIKI_LIVE_WORKSPACE_ID", workspace_id)
        .env("AUTONOMICS_WIKI_LIVE_HARNESS_ID", harness_id)
        .env("AUTONOMICS_WIKI_LIVE_VALID_CITEKEY", valid_citekey)
        .env("AUTONOMICS_WIKI_LIVE_MISSING_CITEKEY", MISSING_CITEKEY)
        .env("AUTONOMICS_WIKI_LIVE_SUPPORT_FRAGMENT", SUPPORT_FRAGMENT)
        .kill_on_drop(true);
    let exit = tokio::time::timeout(Duration::from_secs(360), browser.status()).await;

    daemon.acp.shutdown_all().await;
    let wiki_after = response_json(get(&entry_path)).await;
    let cells_after = response_json(get(&cells_path)).await;
    let attachments_after = response_json(get(&attachments_path)).await;
    let bib_after = response_json(get("/bib/articles")).await;
    daemon.stop().await;

    assert_eq!(wiki_after, wiki_before, "the fixture Wiki entry changed");
    assert_eq!(cells_after, cells_before, "the fixture Wiki cells changed");
    assert_eq!(
        attachments_after, attachments_before,
        "the fixture attachments changed"
    );
    assert_eq!(bib_after, bib_before, "the fixture bibliography changed");
    assert!(
        exit.expect("live ACP browser deadline")
            .expect("launch Playwright live browser")
            .success(),
        "live ACP browser acceptance failed"
    );
}
