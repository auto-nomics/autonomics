//! Offline readiness checks shared by `prepare`, `prepare --check`,
//! the bare-`autonomics` guide, and the serve startup gate.
//!
//! Zero network by design: plugin rev-presence via local git
//! (`plugin::sync::check`), the model via its completion
//! marker (`text_embedding::verify_install`), images via one
//! `podman images` call. The provisioning that fills the gaps these
//! checks find is `prepare`'s job — and the daemon's internal
//! `materialize_registry` sync stays as an idempotent, network-free
//! no-op backstop once the gate has passed.

use std::collections::BTreeSet;
use std::path::PathBuf;

use i18n::t;
use plugin::factory::Plugin;

use crate::commands::panels::load_installed_plugins;

/// The shape of one finding: what is absent or wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapKind {
    Missing,
    Inconsistent,
}

/// One readiness gap: a subject plus why it is not ready.
#[derive(Debug, Clone)]
pub struct Gap {
    pub subject: String,
    pub kind: GapKind,
    pub detail: String,
}

impl Gap {
    fn missing(subject: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            subject: subject.into(),
            kind: GapKind::Missing,
            detail: detail.into(),
        }
    }
}

/// The outcome of one readiness category.
#[derive(Debug, Clone)]
pub enum Category {
    /// Ready, with a human-readable summary.
    Ok(String),
    /// Nothing to check (no plugins.toml / embedding disabled) and why.
    Skipped(String),
    /// One or more findings — fatal for plugins, model (when enabled),
    /// and images; advisory for panels.
    Gap(Vec<Gap>),
    /// The check itself errored (unreadable config, git or podman
    /// missing). Treated like a gap by [`ReadinessReport::has_fatal_gaps`].
    Failed(String),
}

impl Category {
    fn is_ready(&self) -> bool {
        matches!(self, Category::Ok(_) | Category::Skipped(_))
    }
}

/// The full readiness picture: plugins, model, and images are fatal;
/// panels is advisory (a missing bundle only fails the nodes needing
/// it at build time — the deliberate tolerance `panel_bundle_preflight`
/// established).
#[derive(Debug, Clone)]
pub struct ReadinessReport {
    pub plugins: Category,
    pub model: Category,
    pub images: Category,
    pub panels: Category,
}

impl ReadinessReport {
    /// Whether any fatal category blocks daemon startup.
    pub fn has_fatal_gaps(&self) -> bool {
        [
            self.plugins.is_ready(),
            self.model.is_ready(),
            self.images.is_ready(),
        ]
        .iter()
        .any(|ready| !*ready)
    }

    /// Shared human rendering: one line per category, `  ! …` lines
    /// for findings, the prepare hint on every fatal one.
    pub fn print(&self) {
        print!("{}", self.render());
    }

    /// The same rendering as [`Self::print`], as a string — the daemon
    /// child logs it to the file log (its stdout is closed).
    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(&render_category("plugins", &self.plugins, true));
        out.push_str(&render_category("model", &self.model, true));
        out.push_str(&render_category("images", &self.images, true));
        out.push_str(&render_category("panels", &self.panels, false));
        out
    }
}

fn render_category(name: &str, category: &Category, fatal: bool) -> String {
    let mut out = String::new();
    match category {
        Category::Ok(summary) => out.push_str(&format!("{name:<8} ok   {summary}\n")),
        Category::Skipped(why) => out.push_str(&format!("{name:<8} skip {why}\n")),
        Category::Failed(error) => {
            out.push_str(&format!("{name:<8} FAIL {error}\n"));
            if fatal {
                out.push_str(&format!("         {}\n", t!("cli.diag.runPrepare")));
            }
        }
        Category::Gap(gaps) => {
            let hint = if fatal {
                t!("cli.diag.gapHintFatal")
            } else {
                t!("cli.diag.gapHintAdvisory")
            };
            out.push_str(&format!("{name:<8} {} gap{}\n", gaps.len(), hint));
            for gap in gaps {
                let kind = match gap.kind {
                    GapKind::Missing => t!("cli.diag.kindMissing"),
                    GapKind::Inconsistent => t!("cli.diag.kindInconsistent"),
                };
                out.push_str(&format!(
                    "         ! {} [{kind}] {}\n",
                    gap.subject, gap.detail
                ));
            }
        }
    }
    out
}

/// Run every readiness category against `config`. Zero network.
pub async fn check_readiness(config: &gateway::RuntimeConfig) -> ReadinessReport {
    let plugins = check_plugins(config).await;
    // The loaded families feed the images and panels categories; when
    // the plugin check did not pass there is nothing trustworthy to
    // enumerate.
    let loaded = match &plugins {
        Category::Ok(_) => load_installed_plugins(&config.state_dir).ok(),
        // No plugin family is declared at all (no `plugins.toml`):
        // there is no plugin image to enumerate, but the environment
        // catalogue and the built-in script pins still are. An empty
        // family list keeps those checks alive instead of failing the
        // whole report on a missing plugin declaration.
        Category::Skipped(_) => Some(load_installed_plugins(&config.state_dir).unwrap_or_default()),
        _ => None,
    };

    let model = check_model(config).await;
    let images = check_images(config, loaded.as_deref()).await;
    let panels = check_panels(loaded.as_deref());
    ReadinessReport {
        plugins,
        model,
        images,
        panels,
    }
}

/// Plugins: layout usable, every declared source installed at its pin
/// (offline), every manifest valid.
async fn check_plugins(config: &gateway::RuntimeConfig) -> Category {
    let layout = plugin_rsi::PluginStateLayout::open(&config.state_dir);
    if let Err(error) = layout.ensure_v2_directories() {
        return Category::Failed(t!("cli.diag.invalidPluginLayout", error = error).into_owned());
    }
    let root = layout.runtime_root();
    let config_path = config.state_dir.join(plugin::sync::PLUGIN_CONFIG_FILE);
    if !config_path.is_file() {
        return Category::Skipped(
            t!("cli.diag.pluginsNotPresent", path = config_path.display()).into_owned(),
        );
    }

    let report = match plugin::sync::check(&config_path, &root) {
        Ok(report) => report,
        Err(error) => return Category::Failed(error.to_string()),
    };
    let gaps: Vec<Gap> = report
        .entries
        .into_iter()
        .filter(|entry| entry.outcome != plugin::sync::CheckOutcome::Ok)
        .map(|entry| {
            let (kind, label) = match entry.outcome {
                plugin::sync::CheckOutcome::Ok => unreachable!(),
                plugin::sync::CheckOutcome::Missing => {
                    (GapKind::Missing, t!("cli.diag.kindMissing"))
                }
                plugin::sync::CheckOutcome::Inconsistent => {
                    (GapKind::Inconsistent, t!("cli.diag.kindInconsistent"))
                }
            };
            Gap {
                subject: t!("cli.diag.pluginSubject", name = entry.name).into_owned(),
                kind,
                detail: if entry.detail.is_empty() {
                    label.to_string()
                } else {
                    entry.detail
                },
            }
        })
        .collect();
    if !gaps.is_empty() {
        return Category::Gap(gaps);
    }

    // Manifest validity is fail-closed: a declared-but-broken family
    // aborts startup naming the offender.
    match load_installed_plugins(&config.state_dir) {
        Ok(plugins) => {
            let kinds: usize = plugins.iter().map(|p| p.registered_kinds().len()).sum();
            let summary = if plugins.len() == 1 {
                t!(
                    "cli.diag.pluginsSummaryOne",
                    count = plugins.len(),
                    kinds = kinds
                )
            } else {
                t!(
                    "cli.diag.pluginsSummaryMany",
                    count = plugins.len(),
                    kinds = kinds
                )
            }
            .into_owned();
            tracing::info!(families = plugins.len(), kinds, "plugin readiness verified");
            Category::Ok(summary)
        }
        Err(error) => Category::Failed(error.to_string()),
    }
}

/// The embedding model: marker + file-set verification against the
/// configured (or default) directory.
async fn check_model(config: &gateway::RuntimeConfig) -> Category {
    if !config.embedding.enabled {
        return Category::Skipped(t!("cli.diag.modelDisabledSkipped").into_owned());
    }
    if config.embedding.base_url.trim().is_empty() || config.embedding.model.trim().is_empty() {
        return Category::Failed(t!("cli.diag.modelEmptyFailed").into_owned());
    }
    Category::Ok(
        t!(
            "cli.diag.modelOk",
            model = config.embedding.model,
            url = config.embedding.base_url
        )
        .into_owned(),
    )
}

/// Enumerate every digest-pinned image reference the daemon can need
/// at startup: the environment catalog, every loaded plugin family's
/// manifest image, and the built-in script pins. Per-DAG
/// `container_command` images are runtime data and excluded.
pub(crate) async fn enumerate_images(
    config: &gateway::RuntimeConfig,
    plugins: &[Plugin],
) -> color_eyre::Result<BTreeSet<String>> {
    let mut declared: BTreeSet<String> = BTreeSet::new();

    // Environment catalog: opening the registry seeds the file on
    // first launch (the same side effect the daemon performs in
    // SharedInfra::open), so the enumeration sees exactly what the
    // daemon will see.
    let registry_path = config.state_dir.join("plugin-environments.toml");
    let registry = plugin_rsi::EnvironmentRegistry::open(
        &registry_path,
        config.plugin_rsi.environments.clone(),
    )
    .map_err(|error| color_eyre::eyre::eyre!("environment registry: {error}"))?;
    for environment in registry.snapshot().list().values() {
        declared.insert(environment.reference.clone());
    }

    for plugin in plugins {
        declared.insert(plugin.image_reference().to_string());
    }
    declared.extend(nodes_io::builtin_script_images());
    Ok(declared)
}

/// Images: every enumerable digest-pinned reference (environment
/// catalog + plugin manifests + built-in script pins) present in the
/// local podman store.
async fn check_images(config: &gateway::RuntimeConfig, plugins: Option<&[Plugin]>) -> Category {
    let Some(plugins) = plugins else {
        return Category::Failed(t!("cli.diag.imagesEnumFailed").into_owned());
    };
    let declared = match enumerate_images(config, plugins).await {
        Ok(declared) => declared,
        Err(error) => return Category::Failed(error.to_string()),
    };

    // Inventory the exact private backend the daemon creates containers
    // in — never an ambient/default store selected by the user's shell.
    let infra =
        match container_runtime::ContainerExecutionInfra::for_operator_state_dir(&config.state_dir)
        {
            Ok(infra) => infra,
            Err(error) => {
                return Category::Failed(
                    t!("cli.diag.imagesConfigFailed", error = error).into_owned(),
                );
            }
        };
    let local = match container_runtime::images::local_images_with_config(&infra.config).await {
        Ok(local) => local,
        Err(error) => return Category::Failed(error.to_string()),
    };
    let missing: Vec<Gap> = declared
        .iter()
        .filter(|reference| !local.contains(reference))
        .map(|reference| {
            Gap::missing(
                t!("cli.diag.imageSubject", reference = reference),
                t!("cli.diag.imageDetail"),
            )
        })
        .collect();
    if missing.is_empty() {
        Category::Ok(t!("cli.diag.imagesOk", count = declared.len()).into_owned())
    } else {
        Category::Gap(missing)
    }
}

/// Panel bundles (advisory): local-only presence check against the
/// panel cache, exactly the tolerance the old preflight established.
fn check_panels(plugins: Option<&[Plugin]>) -> Category {
    let Some(plugins) = plugins else {
        return Category::Skipped(t!("cli.diag.panelsNoPlugins").into_owned());
    };
    let bundle_ids = plugin::bundles::collect_panel_bundles(plugins);
    if bundle_ids.is_empty() {
        return Category::Ok(t!("cli.diag.panelsNoBundles").into_owned());
    }
    let local = match data_catalog::LocalCatalog::open(data_catalog::default_panel_cache_root()) {
        Ok(local) => local,
        Err(error) => {
            return Category::Failed(t!("cli.diag.panelsCacheFailed", error = error).into_owned());
        }
    };
    let report = plugin::bundles::check_panel_bundles(&bundle_ids, &local);
    let counts = report.counts();
    if counts.unavailable == 0 {
        Category::Ok(
            t!(
                "cli.diag.panelsOk",
                cached = counts.cached + counts.installed,
                total = bundle_ids.len()
            )
            .into_owned(),
        )
    } else {
        Category::Gap(
            report
                .missing_repos()
                .into_iter()
                .map(|repo| {
                    Gap::missing(
                        t!("cli.diag.panelSubject", repo = repo),
                        t!("cli.diag.panelDetail"),
                    )
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok() -> Category {
        Category::Ok("fine".into())
    }

    fn gap() -> Category {
        Category::Gap(vec![Gap::missing("subject", "detail")])
    }

    #[test]
    fn fatal_categories_decide_has_fatal_gaps() {
        let report = |plugins, model, images| ReadinessReport {
            plugins,
            model,
            images,
            panels: Category::Ok("cached".into()),
        };

        // All ready.
        assert!(!report(ok(), ok(), ok()).has_fatal_gaps());
        // Skipped is ready (embedding disabled / no plugins.toml).
        assert!(
            !report(
                Category::Skipped("no plugins.toml".into()),
                Category::Skipped("disabled".into()),
                ok()
            )
            .has_fatal_gaps()
        );
        // Each fatal category, gapped or failed, blocks.
        assert!(report(gap(), ok(), ok()).has_fatal_gaps());
        assert!(report(ok(), gap(), ok()).has_fatal_gaps());
        assert!(report(ok(), ok(), gap()).has_fatal_gaps());
        assert!(report(Category::Failed("git missing".into()), ok(), ok()).has_fatal_gaps());
        assert!(report(ok(), Category::Failed("podman missing".into()), ok()).has_fatal_gaps());
    }

    #[test]
    fn panel_gaps_are_advisory() {
        let report = ReadinessReport {
            plugins: ok(),
            model: ok(),
            images: ok(),
            panels: Category::Gap(vec![Gap::missing("panel bundle 'x'", "not cached")]),
        };
        assert!(
            !report.has_fatal_gaps(),
            "a missing panel bundle never blocks daemon startup"
        );
    }
}
