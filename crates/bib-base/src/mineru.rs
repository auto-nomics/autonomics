//! MinerU cloud PDF extraction (mineru.net API v4).
//!
//! [`MineruExtractor`] is a [`TextExtractor`] that uploads PDFs to the
//! MinerU cloud service and returns the layout-aware markdown it produces
//! (`full.md` from the result zip). Configuration comes from the
//! environment — `MINERU_API_URL` (default `https://mineru.net`) and
//! `MINERU_API_KEY` — the same variable names as jayread, so an existing
//! key works unchanged.
//!
//! ## Wire protocol (v4 "extract by file upload")
//!
//! 1. `POST {base}/api/v4/file-urls/batch` (Bearer) with the file names →
//!    `batch_id` + presigned upload URL.
//! 2. `PUT` the PDF bytes to the presigned URL — **without** an
//!    Authorization header (the signature already scopes the request).
//! 3. Poll `GET {base}/api/v4/extract-results/batch/{batch_id}` every 5 s
//!    until the state is `done` (→ `full_zip_url`) or `failed` (→ `err_msg`).
//! 4. Download the zip and read `{name}/full.md`.
//!
//! The extractor is the fallback after Zotero SDT. If both PDF backends fail
//! (for example an unavailable Zotero runtime and no MinerU key), extraction
//! fails while the original upload remains available for retry.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bib_types::{FileFormat, TextFormat};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::extract::{ExtractedImage, ExtractedText, TextExtractor};

/// Default MinerU cloud endpoint when `MINERU_API_URL` is unset.
pub const DEFAULT_API_URL: &str = "https://mineru.net";

// Per-request timeouts (the shared HTTP client's 60 s total timeout would
// cut off every long-stage call, so each request overrides it).
const SUBMIT_TIMEOUT: Duration = Duration::from_secs(300);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(600);
const POLL_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// Poll at most 120 × 5 s ≈ 10 min, matching the overall deadline.
const MAX_POLL_ATTEMPTS: usize = 120;
const OVERALL_DEADLINE: Duration = Duration::from_secs(600);

/// Defensive caps on the figures kept from a result zip (a paper is far
/// below both; these exist so a pathological zip cannot balloon memory).
/// Shared with the other extractors via [`crate::extract`].
use crate::extract::{
    MAX_EXTRACTED_IMAGES as MAX_FIGURE_IMAGES, MAX_IMAGE_BYTES as MAX_FIGURE_BYTES,
};

// --- MinerU v4 API wire types (private) -------------------------------------

#[derive(Serialize)]
struct BatchUploadRequest {
    files: Vec<BatchUploadFile>,
    model_version: String,
}

#[derive(Serialize)]
struct BatchUploadFile {
    name: String,
}

#[derive(Deserialize)]
struct ApiResponse<T> {
    code: i64,
    msg: String,
    #[serde(default)]
    data: Option<T>,
}

#[derive(Default, Deserialize)]
struct BatchUploadData {
    batch_id: String,
    file_urls: Vec<String>,
}

#[derive(Default, Deserialize)]
struct BatchResultData {
    #[serde(default)]
    extract_result: Vec<ExtractResultItem>,
}

#[derive(Deserialize)]
struct ExtractResultItem {
    state: String,
    #[serde(default)]
    full_zip_url: Option<String>,
    #[serde(default)]
    err_msg: Option<String>,
}

// --- Extractor ---------------------------------------------------------------

#[derive(Clone)]
struct MineruAuth {
    api_url: String,
    api_key: Option<String>,
}

impl MineruAuth {
    fn new(api_url: Option<&str>, api_key: Option<&str>) -> Self {
        Self {
            api_url: api_url
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .map(|url| url.trim_end_matches('/').to_owned())
                .unwrap_or_else(|| DEFAULT_API_URL.to_owned()),
            api_key: api_key
                .map(str::trim)
                .filter(|key| !key.is_empty())
                .map(str::to_owned),
        }
    }
}

/// Cloud [`TextExtractor`] backed by the MinerU v4 API.
pub struct MineruExtractor {
    client: reqwest::Client,
    auth: std::sync::RwLock<MineruAuth>,
    /// Ensures the "key missing" warning is logged once, not per upload.
    warned_missing_key: AtomicBool,
}

impl MineruExtractor {
    /// Build with explicit optional API URL and API key.
    pub fn new(client: reqwest::Client, api_url: Option<&str>, api_key: Option<&str>) -> Self {
        Self {
            client,
            auth: std::sync::RwLock::new(MineruAuth::new(api_url, api_key)),
            warned_missing_key: AtomicBool::new(false),
        }
    }

    /// Build from `MINERU_API_URL` / `MINERU_API_KEY` environment variables.
    ///
    /// Missing key is not an error here — the extractor just reports
    /// `Err` on every call so the fallback chain takes over.
    pub fn from_env(client: reqwest::Client) -> Self {
        let url = std::env::var("MINERU_API_URL").ok();
        let key = std::env::var("MINERU_API_KEY").ok();
        Self::new(client, url.as_deref(), key.as_deref())
    }

    /// Update the MinerU API URL and API key live without restarting.
    pub fn update_credentials(&self, api_url: Option<&str>, api_key: Option<&str>) {
        let next = MineruAuth::new(api_url, api_key);
        let configured = next.api_key.is_some();
        *self.auth.write().expect("mineru auth lock poisoned") = next;
        if configured {
            self.warned_missing_key.store(false, Ordering::Relaxed);
        }
    }

    pub fn has_api_key(&self) -> bool {
        self.auth
            .read()
            .expect("mineru auth lock poisoned")
            .api_key
            .is_some()
    }

    /// Run the v4 upload → poll → download flow and return the zip output.
    async fn extract_markdown(
        &self,
        pdf_bytes: Vec<u8>,
        api_url: &str,
        api_key: &str,
    ) -> Result<MineruZipOutput> {
        let deadline = tokio::time::Instant::now() + OVERALL_DEADLINE;
        let zip_url = self
            .submit_and_poll(pdf_bytes, api_url, api_key, deadline)
            .await?;
        let zip_bytes = self.download_zip(&zip_url).await?;
        markdown_from_zip(&zip_bytes)
    }

    /// Steps 1–3: acquire a presigned URL, upload the bytes, poll to
    /// completion. Returns the result-zip download URL.
    async fn submit_and_poll(
        &self,
        pdf_bytes: Vec<u8>,
        api_url: &str,
        api_key: &str,
        deadline: tokio::time::Instant,
    ) -> Result<String> {
        // Step 1: request a presigned upload URL for one "upload.pdf".
        let batch_url = format!("{api_url}/api/v4/file-urls/batch");
        let request = BatchUploadRequest {
            // Fixed name: the result zip nests entries as upload/full.md,
            // which markdown_from_zip matches by suffix.
            files: vec![BatchUploadFile {
                name: "upload.pdf".to_owned(),
            }],
            model_version: "vlm".to_owned(),
        };
        let response = self
            .client
            .post(&batch_url)
            .timeout(SUBMIT_TIMEOUT)
            .header("Authorization", format!("Bearer {api_key}"))
            .json(&request)
            .send()
            .await
            .map_err(|e| Error::Unknown(format!("MinerU URL request failed: {e}")))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(Error::Unknown(format!(
                "MinerU URL request failed (HTTP {status}): {body}"
            )));
        }
        let api_response: ApiResponse<BatchUploadData> = response
            .json()
            .await
            .map_err(|e| Error::Unknown(format!("MinerU URL response unparsable: {e}")))?;
        if api_response.code != 0 {
            return Err(Error::Unknown(format!(
                "MinerU URL request rejected ({}): {}",
                api_response.code, api_response.msg
            )));
        }
        let data = api_response
            .data
            .ok_or_else(|| Error::Unknown("MinerU response missing data".into()))?;
        let upload_url = data
            .file_urls
            .into_iter()
            .next()
            .ok_or_else(|| Error::Unknown("MinerU response missing file_urls".into()))?;

        // Step 2: PUT the bytes. No Authorization header — the presigned
        // URL signature is bound to the method and expires on its own.
        let put_response = self
            .client
            .put(&upload_url)
            .timeout(UPLOAD_TIMEOUT)
            .body(pdf_bytes)
            .send()
            .await
            .map_err(|e| Error::Unknown(format!("MinerU PDF upload failed: {e}")))?;
        if !put_response.status().is_success() {
            let status = put_response.status();
            let body = put_response.text().await.unwrap_or_default();
            return Err(Error::Unknown(format!(
                "MinerU PDF upload failed (HTTP {status}): {body}"
            )));
        }

        // Step 3: poll every 5 s until done/failed.
        let result_url = format!("{api_url}/api/v4/extract-results/batch/{}", data.batch_id);
        let mut attempts = 0;
        loop {
            if tokio::time::Instant::now() >= deadline {
                return Err(Error::Unknown(
                    "MinerU extraction timed out (10 min overall)".into(),
                ));
            }
            tokio::time::sleep(POLL_INTERVAL).await;

            let response = self
                .client
                .get(&result_url)
                .timeout(POLL_TIMEOUT)
                .header("Authorization", format!("Bearer {api_key}"))
                .send()
                .await
                .map_err(|e| Error::Unknown(format!("MinerU poll failed: {e}")))?;
            if !response.status().is_success() {
                return Err(Error::Unknown(format!(
                    "MinerU poll failed (HTTP {})",
                    response.status()
                )));
            }
            let api_response: ApiResponse<BatchResultData> = response
                .json()
                .await
                .map_err(|e| Error::Unknown(format!("MinerU poll response unparsable: {e}")))?;
            if api_response.code != 0 {
                return Err(Error::Unknown(format!(
                    "MinerU poll rejected ({}): {}",
                    api_response.code, api_response.msg
                )));
            }
            let item = api_response
                .data
                .and_then(|data| data.extract_result.into_iter().next())
                .ok_or_else(|| {
                    Error::Unknown("MinerU poll response missing extract_result".into())
                })?;

            match item.state.as_str() {
                "done" => {
                    return item
                        .full_zip_url
                        .ok_or_else(|| Error::Unknown("MinerU done without full_zip_url".into()));
                }
                "failed" => {
                    return Err(Error::Unknown(format!(
                        "MinerU extraction failed: {}",
                        item.err_msg.unwrap_or_default()
                    )));
                }
                "waiting-file" | "pending" | "running" | "converting" => {
                    attempts += 1;
                    if attempts >= MAX_POLL_ATTEMPTS {
                        return Err(Error::Unknown(
                            "MinerU extraction timed out while polling".into(),
                        ));
                    }
                }
                unknown => {
                    return Err(Error::Unknown(format!(
                        "MinerU reported unknown state: {unknown}"
                    )));
                }
            }
        }
    }

    /// Step 4: download the result zip bytes.
    async fn download_zip(&self, zip_url: &str) -> Result<Vec<u8>> {
        let response = self
            .client
            .get(zip_url)
            .timeout(DOWNLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|e| Error::Unknown(format!("MinerU zip download failed: {e}")))?;
        if !response.status().is_success() {
            return Err(Error::Unknown(format!(
                "MinerU zip download failed (HTTP {})",
                response.status()
            )));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|e| Error::Unknown(format!("MinerU zip read failed: {e}")))?;
        Ok(bytes.to_vec())
    }
}

#[async_trait]
impl TextExtractor for MineruExtractor {
    fn name(&self) -> &'static str {
        "mineru"
    }

    async fn extract(&self, content: &[u8], format: FileFormat) -> Result<ExtractedText> {
        if format != FileFormat::Pdf {
            return Err(Error::Unknown(
                "MinerU only extracts PDFs; other formats go to the local chain".into(),
            ));
        }
        let auth = self.auth.read().expect("mineru auth lock poisoned").clone();
        let Some(api_key) = auth.api_key.as_deref() else {
            if !self.warned_missing_key.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    "MINERU_API_KEY is not set — cloud extraction unavailable, using the local chain"
                );
            }
            return Err(Error::Unknown("MINERU_API_KEY is not set".into()));
        };
        let output = self
            .extract_markdown(content.to_vec(), &auth.api_url, api_key)
            .await?;
        Ok(ExtractedText {
            text: output.markdown,
            format: TextFormat::Markdown,
            extractor: "mineru",
            images: output.images,
            structure: None,
        })
    }
}

/// The parts of a MinerU result zip the bibliography pipeline consumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MineruZipOutput {
    pub markdown: String,
    pub images: Vec<ExtractedImage>,
}

/// Pull `full.md` (and the referenced figure images) out of a MinerU
/// result zip.
///
/// The zip nests entries under the upload name (`upload/full.md`); older
/// downloads may use a bare `full.md`. Images live under `*/images/*` with
/// content-derived names, so they are stored verbatim for later serving.
/// Layout/middle JSON and anything else is ignored. A missing `full.md`
/// fails with the entry list so operators can see what the service
/// actually returned.
pub fn markdown_from_zip(zip_bytes: &[u8]) -> Result<MineruZipOutput> {
    let reader = std::io::Cursor::new(zip_bytes);
    let mut archive = zip::ZipArchive::new(reader)
        .map_err(|e| Error::Unknown(format!("MinerU result zip unreadable: {e}")))?;

    let mut all_names = Vec::with_capacity(archive.len());
    let mut markdown: Option<String> = None;
    let mut images: Vec<ExtractedImage> = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|e| Error::Unknown(format!("MinerU zip entry unreadable: {e}")))?;
        let name = entry
            .name()
            .map_err(|e| Error::Unknown(format!("MinerU zip entry name unreadable: {e}")))?
            .into_owned();
        all_names.push(name.clone());
        if name.ends_with("/full.md") || name == "full.md" {
            let mut text = String::new();
            entry
                .read_to_string(&mut text)
                .map_err(|e| Error::Unknown(format!("MinerU full.md unreadable: {e}")))?;
            markdown = Some(text);
        } else if is_image_entry(&name) {
            let base = name.rsplit('/').next().unwrap_or(&name);
            match crate::stored_files::sanitize_figure_name(base) {
                Some(base) if !images.iter().any(|image| image.name == base) => {
                    let mut data = Vec::new();
                    match entry.read_to_end(&mut data) {
                        Ok(_) if data.len() <= MAX_FIGURE_BYTES => {
                            if images.len() < MAX_FIGURE_IMAGES {
                                images.push(ExtractedImage { name: base, data });
                            } else {
                                tracing::warn!(
                                    entry = %name,
                                    "MinerU zip has more than {MAX_FIGURE_IMAGES} figures; skipping the rest"
                                );
                            }
                        }
                        Ok(_) => tracing::warn!(
                            entry = %name,
                            bytes = data.len(),
                            "MinerU figure exceeds {MAX_FIGURE_BYTES} bytes; skipping"
                        ),
                        Err(error) => tracing::warn!(
                            entry = %name,
                            error = %error,
                            "MinerU figure unreadable; skipping"
                        ),
                    }
                }
                _ => tracing::warn!(entry = %name, "MinerU figure has unsafe name; skipping"),
            }
        }
    }

    let markdown = markdown.ok_or_else(|| {
        Error::Unknown(format!(
            "MinerU result zip has no full.md (entries: {all_names:?})"
        ))
    })?;
    Ok(MineruZipOutput { markdown, images })
}

/// Zip entries under an `images/` directory with a known raster extension.
fn is_image_entry(name: &str) -> bool {
    let under_images = name.contains("/images/") || name.starts_with("images/");
    let extension = name.rsplit('.').next().unwrap_or_default();
    under_images
        && matches!(
            extension.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "gif" | "webp"
        )
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build_test_zip(entries: &[(&str, &str)]) -> Vec<u8> {
        build_test_zip_binary(
            &entries
                .iter()
                .map(|(name, content)| (*name, content.as_bytes().to_vec()))
                .collect::<Vec<_>>(),
        )
    }

    fn build_test_zip_binary(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let cursor = std::io::Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(cursor);
        let options: zip::write::SimpleFileOptions = Default::default();
        for (name, content) in entries {
            zip.start_file(*name, options).expect("start entry");
            zip.write_all(content).expect("write entry");
        }
        let cursor = zip.finish().expect("finish zip");
        cursor.into_inner()
    }

    #[test]
    fn markdown_from_zip_with_directory_prefix() {
        let bytes = build_test_zip(&[
            ("upload/layout.json", "{}"),
            ("upload/full.md", "# Title\n\nbody"),
            ("upload/images/fig1.jpg", "\u{ff}\u{d8}fake"),
        ]);
        let output = markdown_from_zip(&bytes).unwrap();
        assert_eq!(output.markdown, "# Title\n\nbody");
        assert_eq!(output.images.len(), 1);
        assert_eq!(output.images[0].name, "fig1.jpg");
        assert_eq!(output.images[0].data, "\u{ff}\u{d8}fake".as_bytes());
    }

    #[test]
    fn markdown_from_zip_with_bare_name() {
        let bytes = build_test_zip(&[("full.md", "bare")]);
        let output = markdown_from_zip(&bytes).unwrap();
        assert_eq!(output.markdown, "bare");
        assert!(output.images.is_empty());
    }

    #[test]
    fn markdown_from_zip_missing_reports_entries() {
        let bytes = build_test_zip(&[("upload/middle.json", "{}")]);
        let error = markdown_from_zip(&bytes).unwrap_err().to_string();
        assert!(error.contains("no full.md"), "error was: {error}");
        assert!(error.contains("upload/middle.json"), "error was: {error}");
    }

    #[test]
    fn images_collected_deduped_and_filtered() {
        let bytes = build_test_zip_binary(&[
            (
                "upload/full.md",
                b"![](images/aaa.jpg) ![](images/bbb.png)".to_vec(),
            ),
            ("upload/images/aaa.jpg", vec![1, 2, 3]),
            ("upload/images/bbb.png", vec![4]),
            ("upload/images/.hidden.jpg", vec![5]), // leading dot: skipped
            ("upload/images/notes.txt", vec![6]),   // not an image: skipped
            ("upload/images/sub/ccc.jpg", vec![7]), // nested: basename kept
            ("images/ddd.webp", vec![8]),           // bare images/ root: kept
        ]);
        let output = markdown_from_zip(&bytes).unwrap();
        let names: Vec<&str> = output.images.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["aaa.jpg", "bbb.png", "ccc.jpg", "ddd.webp"]);
        assert_eq!(output.images[0].data, vec![1, 2, 3]);
        assert_eq!(output.images[3].data, vec![8]);
    }

    #[test]
    fn image_count_capped() {
        let mut entries = vec![("upload/full.md".to_owned(), b"m".to_vec())];
        for i in 0..(MAX_FIGURE_IMAGES + 5) {
            entries.push((format!("upload/images/f{i:03}.jpg"), vec![i as u8]));
        }
        let bytes = build_test_zip_binary(
            &entries
                .iter()
                .map(|(n, d)| (n.as_str(), d.clone()))
                .collect::<Vec<_>>(),
        );
        let output = markdown_from_zip(&bytes).unwrap();
        assert_eq!(output.images.len(), MAX_FIGURE_IMAGES);
    }

    #[tokio::test]
    async fn non_pdf_rejected_without_key_check() {
        let extractor = MineruExtractor::new(reqwest::Client::new(), None, None);
        let error = extractor.extract(b"hi", FileFormat::Txt).await.unwrap_err();
        assert!(error.to_string().contains("PDF"));
    }

    #[test]
    fn credentials_update_live() {
        let extractor = MineruExtractor::new(reqwest::Client::new(), None, None);
        assert!(!extractor.has_api_key());
        extractor.update_credentials(Some("https://example.org/"), Some("k-1"));
        assert!(extractor.has_api_key());
        extractor.update_credentials(None, None);
        assert!(!extractor.has_api_key());
    }

    #[tokio::test]
    async fn missing_key_errors() {
        // Temporarily clear the env var if inherited from the test runner.
        let previous = std::env::var("MINERU_API_KEY").ok();
        unsafe { std::env::remove_var("MINERU_API_KEY") };
        let extractor = MineruExtractor::from_env(reqwest::Client::new());
        let result = extractor.extract(b"%PDF-1.7", FileFormat::Pdf).await;
        if let Some(key) = previous {
            unsafe { std::env::set_var("MINERU_API_KEY", key) };
        }
        assert!(result.is_err());
    }
}
