//! `autonomics config` — read and change the unified configuration.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use autonomics_config::{ConfigSource, ConfigStore, ExportFormat, Kind, SECTIONS, parse, render};
use clap::Parser;
use i18n::t;
use serde_json::Value as Json;

use crate::cli::{ConfigAction, ConfigArgs, Format};

type Result<T> = std::result::Result<T, color_eyre::Report>;

/// The configuration database for a command that only reads it.
fn read_only() -> Result<ConfigStore> {
    Ok(autonomics_config::open_existing()?
        .unwrap_or_else(|| ConfigStore::open_in_memory().expect("in-memory store")))
}

fn format(fmt: Format) -> ExportFormat {
    match fmt {
        Format::Toml => ExportFormat::Toml,
        Format::Json => ExportFormat::Json,
    }
}

/// Split `runtime.http.proxy_url` into its namespace and field. Section
/// namespaces hold the one inner dot; field names hold none.
fn split_key(key: &str) -> Result<(&'static str, &str)> {
    let (namespace, field) = key
        .rsplit_once('.')
        .ok_or_else(|| color_eyre::eyre::eyre!(t!("cli.config.notAKey", key = key)))?;
    let spec = SECTIONS
        .iter()
        .find(|s| s.namespace == namespace)
        .ok_or_else(|| {
            color_eyre::eyre::eyre!(t!(
                "cli.config.unknownNamespace",
                namespace = namespace,
                known = SECTIONS
                    .iter()
                    .map(|s| s.namespace)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?;
    if spec.field(field).is_none() {
        return Err(color_eyre::eyre::eyre!(t!(
            "cli.config.noSetting",
            namespace = namespace,
            field = field,
            known = spec
                .fields
                .iter()
                .map(|f| f.name)
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Ok((spec.namespace, field))
}

fn describe(source: ConfigSource, env: Option<&str>) -> String {
    match (source, env) {
        (ConfigSource::Env, Some(var)) => t!("cli.config.fromEnv", var = var).to_string(),
        (ConfigSource::Env, None) => "the environment".to_string(),
        (ConfigSource::Db, _) => t!("cli.config.fromDb").to_string(),
        (ConfigSource::Cli, _) => t!("cli.config.fromCli").to_string(),
        (ConfigSource::Default, _) => t!("cli.config.fromDefault").to_string(),
    }
}

fn source_tag(source: ConfigSource) -> &'static str {
    match source {
        ConfigSource::Default => "default",
        ConfigSource::Db => "db",
        ConfigSource::Env => "env",
        ConfigSource::Cli => "cli",
    }
}

/// The effective configuration as one document (secrets redacted).
fn effective(store: &ConfigStore) -> Result<Json> {
    let mut sections = serde_json::Map::new();
    for spec in SECTIONS {
        let resolved = store.resolve(spec.namespace, None)?;
        let sorted: BTreeMap<String, Json> = resolved
            .redacted()
            .into_iter()
            .filter(|(_, value)| !value.is_null())
            .collect();
        sections.insert(
            spec.namespace.to_string(),
            Json::Object(sorted.into_iter().collect()),
        );
    }
    Ok(Json::Object(sections))
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

pub fn run_config(args: ConfigArgs) -> Result<()> {
    let action = args.action.unwrap_or(ConfigAction::Show {
        format: Format::Toml,
        with_sources: false,
    });
    match action {
        ConfigAction::Show {
            format: fmt,
            with_sources,
        } => {
            // Reading never creates the database or migrates it.
            let store = read_only()?;
            if with_sources {
                for spec in SECTIONS {
                    let resolved = store.resolve(spec.namespace, None)?;
                    println!("[{}]", spec.namespace);
                    for field in spec.fields {
                        let origin = &resolved.origins[field.name];
                        let value = resolved
                            .values
                            .get(field.name)
                            .cloned()
                            .unwrap_or(Json::Null);
                        let shown = if resolved.is_secret(field.name) && !value.is_null() {
                            Json::String(autonomics_config::REDACTED.to_string())
                        } else {
                            value
                        };
                        match &origin.env {
                            Some(var) => println!(
                                "{} = {shown}   # {}, {var}",
                                field.name,
                                source_tag(origin.source)
                            ),
                            None => println!(
                                "{} = {shown}   # {}",
                                field.name,
                                source_tag(origin.source)
                            ),
                        }
                    }
                }
                return Ok(());
            }
            print!("{}", render(&effective(&store)?, format(fmt))?);
            Ok(())
        }
        ConfigAction::Get { key } => {
            let (namespace, field) = split_key(&key)?;
            let store = read_only()?;
            let resolved = store.resolve(namespace, None)?;
            let value = resolved.values.get(field).cloned().unwrap_or(Json::Null);
            // A secret is never printed; only whether one is configured.
            let shown = if resolved.is_secret(field) {
                Json::Bool(!value.is_null())
            } else {
                value
            };
            match &shown {
                Json::String(text) => println!("{text}"),
                other => println!("{other}"),
            }
            let origin = &resolved.origins[field];
            eprintln!(
                "{}",
                t!(
                    "cli.config.source",
                    source = describe(origin.source, origin.env.as_deref())
                )
            );
            if resolved.is_secret(field) {
                eprintln!("{}", t!("cli.config.secretHint"));
            }
            Ok(())
        }
        ConfigAction::Set { key, value } => {
            let (namespace, field) = split_key(&key)?;
            let kind = autonomics_config::spec(namespace)?
                .field(field)
                .expect("checked by split_key")
                .kind;
            // Booleans and numbers keep their meaning as typed on the
            // command line; everything else is taken literally.
            let parsed = match kind {
                Kind::Bool | Kind::U64 => kind.parse(&value)?,
                Kind::Str | Kind::Path => Json::String(value.clone()),
            };
            let store = autonomics_config::open()?;
            if let Some(var) = store.set_field(namespace, field, parsed.clone())? {
                eprintln!(
                    "{}",
                    t!(
                        "cli.config.shadowed",
                        key = format!("{namespace}.{field}"),
                        var = var
                    )
                );
            } else {
                println!(
                    "{}",
                    t!(
                        "cli.config.stored",
                        key = format!("{namespace}.{field}"),
                        value = parsed
                    )
                );
            }
            if autonomics_config::spec(namespace)?.restart_required {
                println!("{}", t!("cli.config.restart"));
            }
            Ok(())
        }
        ConfigAction::Unset { key } => {
            let (namespace, field) = split_key(&key)?;
            let store = autonomics_config::open()?;
            if store.unset_field(namespace, field)? {
                println!(
                    "{}",
                    t!("cli.config.forgot", key = format!("{namespace}.{field}"))
                );
            } else {
                println!(
                    "{}",
                    t!("cli.config.notStored", key = format!("{namespace}.{field}"))
                );
            }
            Ok(())
        }
        ConfigAction::Export {
            format: fmt,
            output,
            include_secrets,
        } => {
            let store = autonomics_config::open()?;
            let text = render(&store.export(include_secrets)?, format(fmt))?;
            match output {
                Some(path) => {
                    if include_secrets {
                        write_private(&path, &text)?;
                    } else {
                        std::fs::write(&path, &text)?;
                    }
                    println!("{}", t!("cli.config.wrote", path = path.display()));
                }
                None => print!("{text}"),
            }
            if include_secrets {
                eprintln!("{}", t!("cli.config.secretsWarning"));
            }
            Ok(())
        }
        ConfigAction::Import {
            file,
            format: fmt,
            replace,
            merge,
        } => {
            if replace && merge {
                return Err(color_eyre::eyre::eyre!(t!("cli.config.bothModes")));
            }
            let fmt = match fmt {
                Some(fmt) => format(fmt),
                None => infer_format(&file)?,
            };
            let text = if file.as_os_str() == "-" {
                use std::io::Read;
                let mut text = String::new();
                std::io::stdin().read_to_string(&mut text)?;
                text
            } else {
                std::fs::read_to_string(&file)?
            };
            let document = parse(&text, fmt)?;
            let store = autonomics_config::open()?;
            let report = store.import(&document, replace)?;
            println!(
                "{}",
                t!(
                    "cli.config.imported",
                    sections = report.sections.len(),
                    providers = report.providers,
                    kept = report.kept_secrets
                )
            );
            Ok(())
        }
    }
}

fn infer_format(file: &Path) -> Result<ExportFormat> {
    match file.extension().and_then(|e| e.to_str()) {
        Some("toml") => Ok(ExportFormat::Toml),
        Some("json") => Ok(ExportFormat::Json),
        _ => Err(color_eyre::eyre::eyre!(t!(
            "cli.config.unknownFileFormat",
            path = file.display()
        ))),
    }
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
