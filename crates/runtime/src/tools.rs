//! Tool assembly functions for the default agent configuration.
//!
//! Each function returns a [`Vec<ToolRegistration>`]. Compose them
//! to build custom tool sets, or use [`tool_set_from_config`] to let a
//! [`RuntimeConfig`](crate::config::RuntimeConfig) decide which tools to
//! enable.

use std::sync::Arc;

use agentik_core::tools::ToolRegistration;
use bib_base::LiteratureFiles;
use bib_base::{BibBase, LiteratureGateway};
use chembl::ChEMBLClient;
use gwascatalog_sdk::GwasCatalogClient;
use kegg::KeggClient;
use local_fs::LocalStore;
use opengwas::OpengwasClient;
use opentargets::OpenTargetsClient;
use rcsb::RcsbClient;
use string_sdk::StringDbClient;
use vfs::OpendalFileStorage;

use crate::config::RuntimeConfig;
use crate::error::Result;

/// OpenGWAS tools (GWAS catalog lookup).
///
/// Returns [`crate::Error::Opengwas`] if the OpenGWAS client cannot be constructed
/// (typically because `OPENGWAS_TOKEN` is unset).
pub fn opengwas_tools(workspace: Arc<LocalStore>) -> Result<Vec<ToolRegistration>> {
    opengwas_tools_with_token(workspace, None)
}

/// OpenGWAS tools with an explicit API token. Pass `None` to read from
/// the `OPENGWAS_TOKEN` env var (same as [`opengwas_tools`]).
/// Downloaded files land in the `workspace` directory.
pub fn opengwas_tools_with_token(
    workspace: Arc<LocalStore>,
    token: Option<&str>,
) -> Result<Vec<ToolRegistration>> {
    let opengwas = Arc::new(OpengwasClient::new(token)?);
    Ok(opengwas::opengwas_registrations(opengwas, workspace))
}

/// Open Targets Platform tools (target/disease/drug associations, search).
pub fn opentargets_tools() -> Vec<ToolRegistration> {
    let opentargets = Arc::new(OpenTargetsClient::new());
    opentargets::opentargets_registrations(opentargets)
}

/// ChEMBL tools (molecule/target search, bioactivity previews, and
/// mechanism/indication summaries).
pub fn chembl_tools() -> Vec<ToolRegistration> {
    let chembl = Arc::new(ChEMBLClient::new());
    chembl::chembl_registrations(chembl)
}

/// RCSB PDB tools (structure search, metadata summaries, polymer entities,
/// and bounded structure-file previews).
pub fn rcsb_tools() -> Vec<ToolRegistration> {
    rcsb_tools_with_client(Arc::new(RcsbClient::new()))
}

/// RCSB PDB tools backed by a process-shared client.
pub fn rcsb_tools_with_client(client: Arc<RcsbClient>) -> Vec<ToolRegistration> {
    rcsb::rcsb_registrations(client)
}

/// STRING protein-association tools (identifier resolution, interactions,
/// enrichment, biological summary, and network image preview).
pub fn string_tools() -> Vec<ToolRegistration> {
    let string = Arc::new(
        StringDbClient::builder()
            .build()
            .expect("default STRING client"),
    );
    string_sdk::string_registrations(string)
}

/// KEGG tools (database metadata, entry search/preview, links, ID conversion,
/// and drug interactions). The SDK client enforces KEGG's 3 request/second
/// academic-use limit.
pub fn kegg_tools() -> Vec<ToolRegistration> {
    let client = Arc::new(KeggClient::new());
    kegg::kegg_registrations(client)
}

/// GWAS Catalog tools (curated studies, associations, EFO traits, SNPs,
/// unpublished submissions, summary statistics, full summary-stats file
/// download, and Solr full-text search).
/// Downloaded files land in the `workspace` directory.
pub fn gwascatalog_tools(workspace: Arc<LocalStore>) -> Vec<ToolRegistration> {
    let client = Arc::new(GwasCatalogClient::new());
    gwascatalog_sdk::gwascatalog_registrations(client, workspace)
}

/// Default on-disk location for the bibliography database, mirroring the
/// TUI's `bib` subcommand default (`--db bib.db`). Overridable via the
/// `AUTONOMICS_BIB_DB` environment variable.
pub const DEFAULT_BIB_DB: &str = "bib.db";

/// Bibliography tools: local-library management (`bib_create_collection`, …, `bib_export`).
///
/// Literature *retrieval* flows through the unified
/// `literature_search` / `literature_import` tools (single-call decisions;
/// registered by the multi-agent host from its `BibShared`, see
/// [`crate::RuntimeHost`]).
///
/// `db_path` selects the libSQL file backing [`BibBase`]; pass
/// [`DEFAULT_BIB_DB`] for the conventional location.
///
/// **Note**: this is the single-agent helper. In a multi-agent host,
/// open a [`bib_base::BibShared`] once and reuse its handles — see
/// [`crate::RuntimeHost`]. Each call here builds a fresh
/// `EutilsClient`, `ArxivClient`, `reqwest::Client` and
/// `EuropePmcClient`, which is fine for one agent but wasteful for
/// many.
/// `files` stores the library's original files; `workspace` holds its
/// manuscript projects.
pub async fn bib_tools(
    db_path: &str,
    files: Arc<LiteratureFiles>,
    workspace: Arc<LocalStore>,
) -> Result<Vec<ToolRegistration>> {
    let shared = bib_base::BibShared::open_with_storage(
        db_path,
        Default::default(),
        Some(workspace),
        Some(files),
    )
    .await?;
    Ok(bib_base::bib_all_registrations(Arc::new(shared)))
}

/// Resolves the bibliography DB path: the `AUTONOMICS_BIB_DB` env var if set,
/// otherwise [`DEFAULT_BIB_DB`].
pub fn resolve_bib_db_path() -> String {
    std::env::var("AUTONOMICS_BIB_DB").unwrap_or_else(|_| DEFAULT_BIB_DB.to_string())
}

/// Source-first manuscript tools sharing the bibliography library.
pub async fn writing_tools(bib_db_path: &str) -> Result<Vec<ToolRegistration>> {
    let shared = bib_base::BibShared::open(bib_db_path).await?;
    Ok(crate::manuscript_tools::registrations(
        shared.manuscripts,
        shared.bib.clone(),
        "/root",
    ))
}
async fn writing_tools_with_storage(
    bib_db_path: &str,
    workspace: Arc<LocalStore>,
) -> Result<Vec<ToolRegistration>> {
    let shared = bib_base::BibShared::open_with_storage(
        bib_db_path,
        Default::default(),
        Some(workspace),
        None,
    )
    .await?;
    Ok(crate::manuscript_tools::registrations(
        shared.manuscripts,
        shared.bib.clone(),
        "/root",
    ))
}

/// Build a tool set from a [`RuntimeConfig`], enabling/disabling each
/// tool group according to the config's feature flags and using the
/// config's token overrides.
pub async fn tool_set_from_config(
    file_storage: Arc<OpendalFileStorage>,
    workspace: Arc<LocalStore>,
    files: Arc<LiteratureFiles>,
    config: &RuntimeConfig,
) -> Result<Vec<ToolRegistration>> {
    // Filesystem / shell tools — always enabled.
    let mut tools = vfs::vbash_registrations(file_storage.clone());

    if config.enable_opengwas {
        match opengwas_tools_with_token(workspace.clone(), config.opengwas_token.as_deref()) {
            Ok(opengwas) => tools.extend(opengwas),
            Err(e) => {
                eprintln!("[runtime] WARNING: OpenGWAS tools disabled (token error): {e}");
            }
        }
    }

    if config.enable_opentargets {
        tools.extend(opentargets_tools());
    }

    if config.enable_rcsb {
        tools.extend(rcsb_tools());
    }

    if config.enable_gwascatalog {
        tools.extend(gwascatalog_tools(workspace.clone()));
    }
    if config.enable_string {
        tools.extend(string_tools());
    }

    if config.enable_chembl {
        tools.extend(chembl_tools());
    }

    if config.enable_kegg {
        tools.extend(kegg_tools());
    }

    if config.enable_bibliography {
        match bib_tools(
            &config.bib_db_path.to_string_lossy(),
            files.clone(),
            workspace.clone(),
        )
        .await
        {
            Ok(bib) => tools.extend(bib),
            Err(e) => {
                eprintln!("[runtime] WARNING: bibliography tools disabled: {e}");
            }
        }
    }

    if config.enable_writing {
        match writing_tools_with_storage(&config.bib_db_path.to_string_lossy(), workspace.clone())
            .await
        {
            Ok(wt) => tools.extend(wt),
            Err(e) => {
                eprintln!("[runtime] WARNING: writing tools disabled: {e}");
            }
        }
    }

    tools.push(agentik_shell::tools::registration());
    Ok(tools)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chembl_tools_expose_expected_registrations() {
        let names: Vec<_> = chembl_tools()
            .into_iter()
            .map(|tool| tool.definition.name)
            .collect();
        for name in [
            "chembl_search",
            "chembl_molecule_summary",
            "chembl_target_summary",
        ] {
            assert!(names.contains(&name.to_string()), "missing tool: {name}");
        }
        for removed in [
            "chembl_activities",
            "chembl_mechanisms",
            "chembl_indications",
        ] {
            assert!(
                !names.contains(&removed.to_string()),
                "deregistered tool still present: {removed}"
            );
        }
    }

    #[test]
    fn rcsb_tools_register_preview_and_summary_tools() {
        let tools = rcsb_tools();
        let names = tools
            .iter()
            .map(|tool| tool.definition.name.as_str())
            .collect::<Vec<_>>();

        assert_eq!(names, ["rcsb_structure_preview"]);
    }

    #[test]
    fn string_tool_registrations_are_wired() {
        let registrations = string_tools();
        let names: Vec<_> = registrations
            .iter()
            .map(|registration| registration.definition.name.as_str())
            .collect();
        for name in [
            "string_resolve_identifiers",
            "string_network_summary",
            "string_network_image",
        ] {
            assert!(names.contains(&name), "missing tool: {name}");
        }
        for removed in [
            "string_network_interactions",
            "string_functional_enrichment",
        ] {
            assert!(
                !names.contains(&removed),
                "deregistered tool still present: {removed}"
            );
        }
    }

    #[test]
    fn kegg_tools_are_registered_with_nonempty_schemas() {
        let registrations = kegg_tools();
        let names: Vec<_> = registrations
            .iter()
            .map(|registration| registration.definition.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "kegg_info",
                "kegg_find",
                "kegg_entry_preview",
                "kegg_link",
                "kegg_convert"
            ]
        );
        assert!(
            registrations.iter().all(|registration| {
                !registration.definition.input_schema.properties.is_empty()
            })
        );
    }
}
