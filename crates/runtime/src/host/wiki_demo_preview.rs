use std::sync::Arc;
use std::time::Duration;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::{ToolResult, ToolResultBlock};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use browser_use::{Browser, BrowserOptions};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use wiki::{attachments::MAX_DEMO_BYTES, service::WikiHandle};

const PREVIEW_SCRIPT: &str = include_str!("../../assets/wiki-demo-preview.js");
const PREVIEW_PAGE: &str = include_str!("../../assets/wiki-demo-preview.html");
static PREVIEW_SLOTS: Semaphore = Semaphore::const_new(2);

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
struct PreviewAction {
    name: String,
    #[serde(default)]
    input: Value,
}

#[tool(
    name = "wiki_preview_demo",
    description = "Render draft TSX or a saved Wiki demo in an isolated headless browser. Returns a PNG, runtime diagnostics, and the demo's interaction state, observations, and available actions if exposed by useDemoInteraction. Each call starts a fresh preview. Pass an optional ordered list of actions to inspect the resulting state and image. Previewing does not save or change an attachment."
)]
pub(super) struct PreviewDemoInput {
    #[desc = "Complete draft TSX to preview before saving. Omit when previewing an existing attachment."]
    source: Option<String>,
    #[desc = "Owner Wiki entry UUID for an existing saved demo."]
    entry_id: Option<String>,
    #[desc = "Saved demo attachment UUID. Provide with entry_id instead of source."]
    attachment_id: Option<String>,
    #[desc = "Milliseconds to wait after the first frame and any actions, from 0 to 5000."]
    delay_ms: Option<u64>,
    #[desc = "Up to eight actions in order. Each item is {name, input}; use the names and input descriptions returned by a preview without actions. Input defaults to null."]
    actions: Option<Vec<PreviewAction>>,
}

pub(super) struct PreviewDemoTool {
    pub wiki: Arc<WikiHandle>,
    pub options: BrowserOptions,
}

#[async_trait]
impl ToolFunction for PreviewDemoTool {
    type Input = PreviewDemoInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let delay = input.delay_ms.unwrap_or_default();
        if delay > 5000 {
            return Err(ToolError::ValidationFailed {
                message: "delay_ms must be between 0 and 5000.".into(),
            });
        }
        let source = match (input.source, input.entry_id, input.attachment_id) {
            (Some(source), None, None) => source,
            (None, Some(entry), Some(attachment)) => {
                let (Ok(entry), Ok(attachment)) = (entry.parse(), attachment.parse()) else {
                    return Err(ToolError::ValidationFailed {
                        message: "entry_id and attachment_id must be UUIDs.".into(),
                    });
                };
                match self.wiki.get_demo(entry, attachment).await {
                    Ok((_, source)) => source,
                    Err(error) => return Ok(ToolResult::error(error.to_string())),
                }
            }
            _ => {
                return Err(ToolError::ValidationFailed {
                    message: "Provide draft source or both entry_id and attachment_id.".into(),
                });
            }
        };
        if source.trim().is_empty() || source.len() > MAX_DEMO_BYTES {
            return Err(ToolError::ValidationFailed {
                message: "Demo source must be nonempty and no larger than 256 KiB.".into(),
            });
        }
        let actions = input.actions.unwrap_or_default();
        let count = actions.len();
        let actions = serde_json::to_string(&actions).expect("preview actions are JSON");
        if count > 8 || actions.len() > 16_384 {
            return Err(ToolError::ValidationFailed {
                message: "Preview supports up to eight actions and 16 KiB of action input.".into(),
            });
        }
        let _permit = PREVIEW_SLOTS
            .acquire()
            .await
            .expect("preview slots never close");
        let options = BrowserOptions {
            executable: self.options.executable.clone(),
            no_sandbox: self.options.no_sandbox,
            extra_args: vec!["--disable-background-networking".into()],
            ..BrowserOptions::default()
        };
        match tokio::time::timeout(
            Duration::from_secs(25),
            render(options, &source, delay, &actions),
        )
        .await
        {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(error)) => Ok(ToolResult::error(format!("Demo preview failed: {error:#}"))),
            Err(_) => Ok(ToolResult::error(
                "Demo preview timed out. Check that the component renders visible content and its initialization completes.",
            )),
        }
    }
}

async fn render(
    mut options: BrowserOptions,
    source: &str,
    delay: u64,
    actions: &str,
) -> anyhow::Result<ToolResult> {
    let profile = tempfile::tempdir()?;
    options.user_data_dir = Some(profile.path().to_path_buf());
    let mut browser = Browser::launch(options).await?;
    let result = capture(&browser, source, delay, actions).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), browser.close()).await;
    result
}

async fn capture(
    browser: &Browser,
    source: &str,
    delay: u64,
    actions: &str,
) -> anyhow::Result<ToolResult> {
    let tab = browser.new_tab().await?;
    tab.set_content(PREVIEW_PAGE).await?;
    let source_json = serde_json::to_string(source)?;
    tab.evaluate(&format!(
        "(() => {{ {PREVIEW_SCRIPT}\nwindow.demoPreviewState = {{status:'loading',consoleErrors:[]}};
window.startWikiDemoPreview({source_json}, {delay}, window.demoPreviewState, {actions}); return true; }})()"
    ))
    .await?;
    loop {
        let mut state = tab.evaluate("window.demoPreviewState").await?;
        match state["status"].as_str() {
            Some("loading") => tokio::time::sleep(Duration::from_millis(75)).await,
            Some("error") => return Ok(ToolResult::error(state.to_string())),
            Some("ready") => {
                let viewport = tab
                    .evaluate("({width: innerWidth, height: innerHeight})")
                    .await?;
                state["clipped"] = json!(
                    state["height"]
                        .as_f64()
                        .zip(viewport["height"].as_f64())
                        .is_some_and(|(demo, viewport)| demo > viewport)
                );
                state["viewport"] = viewport;
                state["delay_ms"] = json!(delay);
                return Ok(ToolResult::with_blocks(vec![
                    ToolResultBlock::text(state.to_string()),
                    ToolResultBlock::image_base64(
                        "image/png",
                        STANDARD.encode(tab.screenshot().await?),
                    ),
                ]));
            }
            _ => anyhow::bail!("Preview did not initialize: {}", state),
        }
    }
}
