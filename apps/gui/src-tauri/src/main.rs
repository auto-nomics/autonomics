#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod gateway;
mod request_cancellation;

fn main() {
    if manuscript_engine::run_worker_if_requested() {
        return;
    }
    #[cfg(target_os = "linux")]
    {
        // NVIDIA + WebKitGTK can present an empty compositor layer unless
        // legacy rendering is forced. Operators can still override either.
        if std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_none() {
            unsafe { std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1") };
        }
        if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
        }
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            gateway::probe,
            gateway::api,
            gateway::enroll_compute,
            gateway::cancel_api_request,
            gateway::start_events,
            gateway::frontend_ready,
            gateway::upload_bib_fulltext,
            gateway::upload_wiki_image,
            gateway::wiki_image_raw,
            gateway::vfs_download_raw,
            gateway::vfs_upload,
            gateway::bib_fulltext_raw,
            gateway::bib_attachment_preview_read,
            gateway::manuscript_artifact_raw,
            gateway::save_bib_export,
            gateway::save_binary_export,
            gateway::save_bib_attachment
        ])
        .setup(|app| {
            gateway::install(app);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Autonomics GUI");
}
