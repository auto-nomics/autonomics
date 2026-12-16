//! Bibliography management commands.

use i18n::t;

use crate::cli::{
    BibAction, BibArgs, ExportArgs, InfoArgs, ListArgs, ReextractArgs, RequestsArgs, UploadArgs,
};
use autonomics_tui::widgets::bibliography::{BibliographyState, BibliographyWidget};
use bib_base::LiteratureFiles;
use bib_base::{literature_address, stored_fulltext};
use crossterm::event::{Event, KeyCode, KeyModifiers};
use ratatui::prelude::StatefulWidget as _;

pub async fn run_bib(bib: BibArgs) -> color_eyre::Result<()> {
    let db_path = bib
        .db
        .clone()
        .unwrap_or_else(|| gateway::RuntimeConfig::default().bib_db_path);
    let config = gateway::RuntimeConfig::builder()
        .bib_db_path(&db_path)
        .build();
    let file_storage = gateway::bibliography_file_storage(&config)?;
    if matches!(&bib.action, BibAction::RepairStorage) {
        let shared = bib_base::BibShared::open(&db_path)
            .await?
            .with_file_storage(file_storage);
        let count = bib_base::managed_fulltext::repair_legacy_open_access(&shared).await?;
        println!("{}", t!("cli.bib.repairDone", count = count));
        return Ok(());
    }
    let db = bib_base::BibBase::open(&db_path.to_string_lossy()).await?;
    match bib.action {
        BibAction::RepairStorage => unreachable!("handled before opening the CLI database"),
        BibAction::Upload(args) => run_bib_upload(&db, &file_storage, args).await,
        BibAction::Reextract(args) => run_bib_reextract(&db, &file_storage, args).await,
        BibAction::Requests(args) => run_bib_requests(&db, args).await,
        BibAction::Info(args) => run_bib_info(&db, args).await,
        BibAction::List(args) => run_bib_list(&db, args).await,
        BibAction::Export(args) => run_bib_export(&db, args).await,
        BibAction::Tui => run_bib_tui(&db).await,
    }
}

async fn run_bib_upload(
    db: &bib_base::BibBase,
    file_storage: &LiteratureFiles,
    args: UploadArgs,
) -> color_eyre::Result<()> {
    // 1. Verify article exists.
    let article = db.get_article(&args.article_id).await?.ok_or_else(|| {
        color_eyre::eyre::eyre!(
            "{}",
            t!("cli.bib.articleNotFoundImport", id = args.article_id)
        )
    })?;

    // 2. Read the file.
    let content = std::fs::read(&args.pdf).map_err(|e| {
        color_eyre::eyre::eyre!(
            "{}",
            t!("cli.bib.readFailed", path = args.pdf.display(), error = e)
        )
    })?;
    let file_size = content.len() as i64;

    // 3. Detect format from extension.
    let ext = args
        .pdf
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("txt");
    let format = bib_base::FileFormat::from_extension(ext);

    // 4. Extract text with the full chain (MinerU cloud → local). The CLI
    // waits inline, so the stored row is already final when this returns.
    use bib_base::TextExtractor;
    let extractor = bib_base::default_extractor(bib_base::BibHttpOptions::default().build_client());
    let extraction = extractor.extract(&content, format).await;
    let (extracted, extract_error) = match &extraction {
        Ok(extracted) => (Some(extracted), None),
        Err(error) => {
            tracing::warn!(
                filename = %args.pdf.display(),
                error = %error,
                "failed to extract full-text content; storing original bytes only"
            );
            (None, Some(error.to_string()))
        }
    };
    let text_len = extracted
        .as_ref()
        .map_or(0, |text| text.text.chars().count());

    // 5. Store the original in the same literature directory used by the runtime and HTTP API.
    let filename = args
        .pdf
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("upload.txt");
    let stored = stored_fulltext(&args.article_id, filename, &content);
    let virtual_path = literature_address(&stored.path).ok_or_else(|| {
        color_eyre::eyre::eyre!("stored full-text address is not a literature address")
    })?;
    file_storage
        .write_bytes(&virtual_path, content.clone())
        .await?;
    let ft = bib_base::FullText {
        article_id: args.article_id.clone(),
        attachment_key: None,
        file_path: stored.path,
        file_format: format,
        text_content: extracted.as_ref().map(|text| text.text.clone()),
        source: bib_base::FullTextSource::UserUpload,
        file_hash: Some(stored.file_hash),
        file_size: Some(file_size),
        uploaded_at: Some(chrono::Utc::now()),
        // CLI uploads wait for extraction inline, so the result is final:
        // done + provenance on success, failed + message otherwise.
        extract_status: Some(if extraction.is_ok() {
            bib_base::ExtractStatus::Done
        } else {
            bib_base::ExtractStatus::Failed
        }),
        text_format: extracted.as_ref().map(|text| text.format),
        extracted_by: extracted.as_ref().map(|text| text.extractor.to_string()),
        extract_error,
    };
    let previous = db.get_fulltext(&args.article_id).await?;
    if let Err(error) = db.upsert_fulltext(&ft).await {
        if previous.as_ref().map(|old| old.file_path.clone()) != Some(ft.file_path.clone()) {
            let _ = file_storage.delete(&virtual_path).await;
        }
        return Err(error.into());
    }
    if let Some(previous) = previous {
        if previous.file_path != ft.file_path {
            if let Some(old_path) = literature_address(&previous.file_path) {
                let _ = file_storage.delete(&old_path).await;
            }
        }
    }

    // 6. Update fetch_status if collection context provided.
    if let Some(ref cid) = args.collection_id {
        db.update_fetch_status(
            cid,
            &args.article_id,
            bib_base::FetchStatus::FulltextAvailable,
        )
        .await?;
        println!(
            "{}",
            t!(
                "cli.bib.uploadedWithCollection",
                title = article.title,
                bytes = file_size,
                chars = text_len,
                cid = cid
            )
        );
    } else {
        println!(
            "{}",
            t!(
                "cli.bib.uploadedTip",
                title = article.title,
                bytes = file_size,
                chars = text_len
            )
        );
    }

    Ok(())
}

async fn run_bib_reextract(
    db: &bib_base::BibBase,
    file_storage: &LiteratureFiles,
    args: ReextractArgs,
) -> color_eyre::Result<()> {
    let extractor = bib_base::default_extractor(bib_base::BibHttpOptions::default().build_client());

    let targets: Vec<String> = if let Some(article_id) = args.article_id.as_deref() {
        db.get_fulltext(article_id).await?.ok_or_else(|| {
            color_eyre::eyre::eyre!("{}", t!("cli.bib.noFullTextStored", id = article_id))
        })?;
        vec![article_id.to_owned()]
    } else if args.all_missing {
        db.list_articles_needing_extraction()
            .await?
            .into_iter()
            .map(|pending| pending.article_id)
            .collect()
    } else {
        return Err(color_eyre::eyre::eyre!(
            "{}",
            t!("cli.bib.specifyReextractTarget")
        ));
    };

    if targets.is_empty() {
        println!("{}", t!("cli.bib.noReextractNeeded"));
        return Ok(());
    }

    let total = targets.len();
    let mut succeeded = 0;
    for (index, article_id) in targets.iter().enumerate() {
        match bib_base::run_extraction_parts(db, file_storage, extractor.as_ref(), article_id).await
        {
            Ok(extracted) => {
                succeeded += 1;
                println!(
                    "{}",
                    t!(
                        "cli.bib.reextractDone",
                        index = index + 1,
                        total = total,
                        id = article_id,
                        chars = extracted.text.chars().count(),
                        extractor = extracted.extractor
                    )
                );
            }
            Err(message) => {
                println!(
                    "{}",
                    t!(
                        "cli.bib.reextractFailed",
                        index = index + 1,
                        total = total,
                        id = article_id,
                        message = message
                    )
                );
            }
        }
    }
    println!(
        "{}",
        t!(
            "cli.bib.extractionsSucceeded",
            succeeded = succeeded,
            total = total
        )
    );
    Ok(())
}

async fn run_bib_requests(db: &bib_base::BibBase, args: RequestsArgs) -> color_eyre::Result<()> {
    let requests = db
        .list_fulltext_requests(args.collection_id.as_deref())
        .await?;

    if requests.is_empty() {
        println!("{}", t!("cli.bib.noPendingRequests"));
        return Ok(());
    }

    println!(
        "{}",
        t!("cli.bib.pendingRequestsHeader", count = requests.len())
    );
    println!("{:-<80}", "");

    for ca in &requests {
        let article = db.get_article(&ca.article_id).await.ok().flatten();
        let metadata_missing = t!("cli.bib.metadataMissing");
        let title = article
            .as_ref()
            .map(|a| a.title.as_str())
            .unwrap_or(metadata_missing.as_ref());
        let doi = article.as_ref().and_then(|a| a.doi().map(String::from));
        let year = article.as_ref().and_then(|a| a.year);

        println!("  Article : {}", ca.article_id);
        println!("  Title   : {title}");
        if let Some(ref doi) = doi {
            println!("  DOI     : {doi}");
        }
        if let Some(year) = year {
            println!("  Year    : {year}");
        }
        println!("  Collection: {}", ca.collection_id);
        if let Some(ref note) = ca.note {
            println!("  Note    : {note}");
        }
        println!();
    }

    println!("{}", t!("cli.bib.requestsUploadHint"));
    Ok(())
}

async fn run_bib_info(db: &bib_base::BibBase, args: InfoArgs) -> color_eyre::Result<()> {
    let article = db.get_article(&args.article_id).await?.ok_or_else(|| {
        color_eyre::eyre::eyre!("{}", t!("cli.bib.articleNotFound", id = args.article_id))
    })?;

    let fulltext = db.get_fulltext(&args.article_id).await?;

    println!("{}", t!("cli.bib.infoArticle", title = article.title));
    if let Some(ref journal) = article.journal {
        println!("{}", t!("cli.bib.infoJournal", journal = journal));
    }
    if let Some(year) = article.year {
        println!("{}", t!("cli.bib.infoYear", year = year));
    }
    if let Some(ref doi) = article.doi() {
        println!("{}", t!("cli.bib.infoDoi", doi = doi));
    }
    println!();

    match fulltext {
        Some(ft) => {
            println!("{}", t!("cli.bib.infoFulltextAvailable"));
            println!(
                "{}",
                t!("cli.bib.infoFormat", format = ft.file_format.as_str())
            );
            println!("{}", t!("cli.bib.infoSource", source = ft.source.as_str()));
            println!("{}", t!("cli.bib.infoPath", path = ft.file_path));
            if let Some(size) = ft.file_size {
                println!("{}", t!("cli.bib.infoSize", size = size));
            }
            if let Some(ref text) = ft.text_content {
                println!("{}", t!("cli.bib.infoText", chars = text.len()));
                let preview = if text.len() > 200 {
                    format!("{}…", &text[..200])
                } else {
                    text.clone()
                };
                println!("{}", t!("cli.bib.infoPreview", preview = preview));
            }
        }
        None => {
            println!("{}", t!("cli.bib.infoFulltextMissing"));
        }
    }

    Ok(())
}

async fn run_bib_list(db: &bib_base::BibBase, args: ListArgs) -> color_eyre::Result<()> {
    let count = db.article_count().await?;
    println!("{}", t!("cli.bib.libraryCount", count = count));

    let limit = args.limit.unwrap_or(50).clamp(1, 500);
    let query = args.query.as_deref().unwrap_or("");
    let hits = db.search_articles(query, limit, 0).await?;

    if hits.is_empty() {
        println!("{}", t!("cli.bib.noArticlesFound"));
        return Ok(());
    }

    println!(
        "{:<20} {:<6} {:<10}{}",
        t!("cli.bib.listHeaderId"),
        t!("cli.bib.listHeaderYear"),
        t!("cli.bib.listHeaderDoi"),
        t!("cli.bib.listHeaderTitle")
    );
    println!("{:-<80}", "");

    for hit in &hits {
        let article = db.get_article(&hit.article_id).await.ok().flatten();
        let year = article
            .as_ref()
            .and_then(|a| a.year)
            .map(|y| y.to_string())
            .unwrap_or_default();
        let doi = article
            .as_ref()
            .and_then(|a| a.doi().map(String::from))
            .unwrap_or_default();
        let title = &hit.title;
        println!("{:<20} {:<6} {:<10} {}", hit.article_id, year, doi, title);
    }

    Ok(())
}

async fn run_bib_export(db: &bib_base::BibBase, args: ExportArgs) -> color_eyre::Result<()> {
    let format = match args.format.to_lowercase().as_str() {
        "ris" => bib_base::ExportFormat::Ris,
        "markdown" | "md" => bib_base::ExportFormat::Markdown,
        "csl_json" | "json" => bib_base::ExportFormat::CslJson,
        _ => bib_base::ExportFormat::Bibtex,
    };

    let articles = db
        .query_collection_articles(bib_base::collections::CollectionQuery {
            collection_id: args.collection_id,
            include_descendants: args.include_descendants,
            unfiled: false,
            query: String::new(),
            limit: args.limit.unwrap_or(i64::MAX as usize).max(1),
            offset: 0,
        })
        .await?
        .articles;

    if articles.is_empty() {
        println!("{}", t!("cli.bib.noArticlesToExport"));
        return Ok(());
    }

    let rendered = bib_base::render_all(&articles, format);

    match &args.output {
        Some(path) => {
            std::fs::write(path, &rendered)?;
            println!(
                "{}",
                t!(
                    "cli.bib.exported",
                    count = articles.len(),
                    path = path.display(),
                    format = format.extension()
                )
            );
        }
        None => {
            println!("{}", rendered);
        }
    }

    Ok(())
}

async fn run_bib_tui(db: &bib_base::BibBase) -> color_eyre::Result<()> {
    use std::io::{self, Stdout, Write, stdout};

    use crossterm::{
        execute,
        terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
    };
    use ratatui::{Terminal, backend::CrosstermBackend};

    let mut state = BibliographyState::default();
    if let Err(error) = reload_bibliography(db, &mut state).await {
        state.error = Some(error.to_string());
    }
    load_selected_details(db, &mut state).await;

    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    let result = run_bibliography_loop(db, &mut terminal, &mut state).await;
    execute!(stdout(), LeaveAlternateScreen)?;
    disable_raw_mode()?;
    stdout().flush()?;
    result
}

async fn run_bibliography_loop(
    db: &bib_base::BibBase,
    terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>,
    state: &mut BibliographyState,
) -> color_eyre::Result<()> {
    loop {
        terminal.draw(|frame| {
            BibliographyWidget::default().render(frame.area(), frame.buffer_mut(), state)
        })?;
        if !crossterm::event::poll(std::time::Duration::from_millis(250))? {
            continue;
        }
        let Event::Key(key) = crossterm::event::read()? else {
            continue;
        };
        if key.kind != crossterm::event::KeyEventKind::Press {
            continue;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            break Ok(());
        }
        if key.code == KeyCode::Char('r')
            && state.focus != autonomics_tui::widgets::bibliography::BibliographyFocus::Search
        {
            if let Err(error) = reload_bibliography(db, state).await {
                state.error = Some(error.to_string());
            }
            load_selected_details(db, state).await;
            continue;
        }
        if matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
            && state.focus != autonomics_tui::widgets::bibliography::BibliographyFocus::Search
        {
            break Ok(());
        }

        let before = state.selected_article.clone();
        state.handle_key(key);
        if state.pending_search_reload {
            state.pending_search_reload = false;
            if let Err(error) = reload_bibliography(db, state).await {
                state.error = Some(error.to_string());
            }
        }
        if before != state.selected_article {
            load_selected_details(db, state).await;
        }
    }
}

async fn reload_bibliography(
    db: &bib_base::BibBase,
    state: &mut BibliographyState,
) -> bib_base::Result<()> {
    let query = state.query.trim().to_string();
    let collections = db.list_collections(None).await?;
    let articles = db
        .query_collection_articles(bib_base::collections::CollectionQuery {
            collection_id: None,
            include_descendants: false,
            unfiled: false,
            query: query.clone(),
            limit: i64::MAX as usize,
            offset: 0,
        })
        .await?
        .articles;
    state.authoritative_query = query;
    state.set_snapshot(collections, articles);
    state.status = format!("{} articles loaded", state.articles.len());
    state.error = None;
    Ok(())
}

async fn load_selected_details(db: &bib_base::BibBase, state: &mut BibliographyState) {
    let Some(article_id) = state.selected_article.clone() else {
        return;
    };
    let fulltext = match db.get_fulltext(&article_id).await {
        Ok(fulltext) => fulltext,
        Err(error) => {
            state.error = Some(format!("full text load failed: {error}"));
            None
        }
    };
    let annotations = match db.list_annotations(&article_id, None).await {
        Ok(annotations) => annotations,
        Err(error) => {
            state.error = Some(format!("notes load failed: {error}"));
            Vec::new()
        }
    };
    state.set_details(article_id, fulltext, annotations);
}
