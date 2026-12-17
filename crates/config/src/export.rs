//! Export and import of the persisted configuration as one document
//! (TOML or JSON), so a configuration can be versioned, reviewed and
//! moved between machines.

use std::sync::Arc;

use serde_json::{Map, Value};

use crate::store::{
    is_redacted, query_one, query_rows, read_section, scope, table_exists, write_section,
};
use crate::{ConfigError, ConfigStore, REDACTED, Result};

impl ConfigStore {
    /// Every persisted configuration: `sections` (by namespace), the
    /// `providers` rows and the `model_groups` with their members. Secrets
    /// are replaced by `<redacted>` unless `include_secrets` is set.
    pub fn export(&self, include_secrets: bool) -> Result<Value> {
        let mut sections = Map::new();
        for spec in crate::sections::SECTIONS {
            let values = self.section(spec.namespace)?;
            let values: Map<String, Value> = if include_secrets {
                values
            } else {
                values
                    .into_iter()
                    .map(|(key, value)| {
                        let secret = spec.field(&key).is_some_and(|f| f.secret);
                        let value = if secret && !value.is_null() {
                            Value::String(REDACTED.to_string())
                        } else {
                            value
                        };
                        (key, value)
                    })
                    .collect()
            };
            sections.insert(spec.namespace.to_string(), Value::Object(values));
        }
        let secrets = Arc::clone(&self.secrets);
        self.with_conn_cfg(move |handle| async move {
            let conn = handle.connect().await?;
            let mut providers = Vec::new();
            if table_exists(&conn, "providers").await? {
                let rows = query_rows(
                    &conn,
                    "SELECT name, provider_type, base_url, auth_method, api_key FROM providers
                     ORDER BY name",
                    (),
                )
                .await?;
                for row in rows {
                    let name: String = row.get(0)?;
                    let provider_type: String = row.get(1)?;
                    let base_url: String = row.get(2)?;
                    let auth_method: String = row.get(3)?;
                    let api_key: String = row.get(4)?;
                    let key = if api_key.is_empty() {
                        Value::String(String::new())
                    } else if include_secrets {
                        Value::String(
                            secrets.reveal(&scope("providers", &name, "api_key"), &api_key)?,
                        )
                    } else {
                        Value::String(REDACTED.to_string())
                    };
                    providers.push(serde_json::json!({
                        "name": name,
                        "provider_type": provider_type,
                        "base_url": base_url,
                        "auth_method": auth_method,
                        "api_key": key,
                    }));
                }
            }
            let mut groups = Vec::new();
            if table_exists(&conn, "model_groups").await? {
                let group_rows = query_rows(
                    &conn,
                    "SELECT id, name, strategy, created_at, updated_at FROM model_groups
                     ORDER BY name",
                    (),
                )
                .await?;
                for row in group_rows {
                    let id: String = row.get(0)?;
                    let mut group = serde_json::json!({
                        "id": id,
                        "name": row.get::<String>(1)?,
                        "strategy": row.get::<String>(2)?,
                        "created_at": row.get::<i64>(3)?,
                        "updated_at": row.get::<i64>(4)?,
                    });
                    let member_rows = query_rows(
                        &conn,
                        "SELECT position, provider_name, model_name, weight
                         FROM model_group_members WHERE group_id = ?1 ORDER BY position",
                        (id.as_str(),),
                    )
                    .await?;
                    let mut members = Vec::with_capacity(member_rows.len());
                    for row in member_rows {
                        members.push(serde_json::json!({
                            "position": row.get::<i64>(0)?,
                            "provider_name": row.get::<String>(1)?,
                            "model_name": row.get::<String>(2)?,
                            "weight": row.get::<i64>(3)?,
                        }));
                    }
                    group["members"] = Value::Array(members);
                    groups.push(group);
                }
            }
            Ok(serde_json::json!({
                "sections": sections,
                "providers": providers,
                "model_groups": groups,
            }))
        })
    }

    /// Write an exported document into the database in one transaction.
    /// With `replace`, stored sections are overwritten wholesale; with
    /// `merge`, only the fields present in the document are written.
    /// `<redacted>` placeholders never replace a stored secret. Model
    /// groups are read back by the model actor from the same tables, so
    /// they need no import of their own.
    pub fn import(&self, document: &Value, replace: bool) -> Result<ImportReport> {
        let document = document.clone();
        let secrets = Arc::clone(&self.secrets);
        self.with_conn_cfg(move |handle| async move {
            let object = document
                .as_object()
                .ok_or_else(|| ConfigError::Invalid("configuration must be a table".into()))?;
            let mut report = ImportReport::default();
            let mut conn = handle.connect().await?;
            let tx = conn.transaction().await?;
            if let Some(Value::Object(sections)) = object.get("sections") {
                for (namespace, values) in sections {
                    let values = values
                        .as_object()
                        .ok_or_else(|| ConfigError::Invalid(format!("{namespace} must be a table")))?;
                    let spec = crate::sections::spec(namespace)?;
                    // `replace` drops stored fields the document omits;
                    // `merge` keeps them.
                    let mut stored = if replace {
                        Map::new()
                    } else {
                        read_section(&tx, namespace).await?
                    };
                    let mut writes: Vec<(String, Value)> = Vec::new();
                    for (key, value) in values {
                        let field = spec.field(key).ok_or_else(|| {
                            ConfigError::UnknownField(namespace.clone(), key.clone())
                        })?;
                        if field.secret && is_redacted(value) {
                            continue;
                        }
                        if value.is_null() {
                            stored.remove(key);
                            continue;
                        }
                        writes.push((key.clone(), value.clone()));
                    }
                    for (key, value) in &writes {
                        stored.insert(key.clone(), value.clone());
                    }
                    crate::sections::validate_values(namespace, &stored)?;
                    for (key, value) in writes {
                        if spec.field(&key).is_some_and(|f| f.secret) {
                            stored.insert(
                                key.clone(),
                                Value::String(secrets.protect(
                                    &scope(namespace, "", &key),
                                    value.as_str().unwrap_or(""),
                                )),
                            );
                        }
                    }
                    write_section(&tx, namespace, &stored).await?;
                    report.sections.push(namespace.clone());
                }
            }
            if let Some(Value::Array(providers)) = object.get("providers") {
                if table_exists(&tx, "providers").await? {
                    for provider in providers {
                        let name = provider["name"].as_str().unwrap_or_default();
                        if name.is_empty() {
                            return Err(ConfigError::Invalid("provider without a name".into()));
                        }
                        let keep_key = is_redacted(&provider["api_key"]);
                        if keep_key {
                            report.kept_secrets += 1;
                        }
                        let provider_type = provider["provider_type"].as_str().unwrap_or_default().to_string();
                        let base_url = provider["base_url"].as_str().unwrap_or_default().to_string();
                        let auth_method = provider["auth_method"].as_str().unwrap_or_default().to_string();
                        let api_key = provider["api_key"].as_str().unwrap_or_default();
                        let sealed = secrets.protect(&scope("providers", name, "api_key"), api_key);
                        let existing: Option<i64> = query_one(
                            &tx,
                            "SELECT id FROM providers WHERE name = ?1",
                            (name,),
                        )
                        .await
                        .ok()
                        .flatten()
                        .and_then(|row| row.get::<i64>(0).ok());
                        match existing {
                            Some(id) if keep_key => {
                                tx.execute(
                                    "UPDATE providers SET provider_type = ?1, base_url = ?2,
                                     auth_method = ?3 WHERE id = ?4",
                                    turso::params![provider_type, base_url, auth_method, id],
                                )
                                .await?;
                            }
                            Some(id) => {
                                tx.execute(
                                    "UPDATE providers SET provider_type = ?1, base_url = ?2,
                                     auth_method = ?3, api_key = ?4 WHERE id = ?5",
                                    turso::params![
                                        provider_type,
                                        base_url,
                                        auth_method,
                                        sealed,
                                        id
                                    ],
                                )
                                .await?;
                            }
                            None => {
                                tx.execute(
                                    "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
                                     VALUES (?1, ?2, ?3, ?4, ?5)",
                                    turso::params![
                                        name,
                                        provider_type,
                                        base_url,
                                        sealed,
                                        auth_method
                                    ],
                                )
                                .await?;
                            }
                        }
                        report.providers += 1;
                    }
                }
            }
            tx.commit().await?;
            Ok(report)
        })
    }
}

/// What an import wrote.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ImportReport {
    /// Sections that were written.
    pub sections: Vec<String>,
    /// Provider rows written.
    pub providers: usize,
    /// Secrets left as they were because the document held a placeholder.
    pub kept_secrets: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider_table(store: &ConfigStore) {
        store
            .with_conn(|handle| async move {
                let conn = handle.connect().await?;
                conn.execute(
                    "CREATE TABLE providers (
                        id INTEGER PRIMARY KEY, name TEXT UNIQUE, provider_type TEXT,
                        base_url TEXT, api_key TEXT NOT NULL, auth_method TEXT)",
                    (),
                )
                .await?;
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn redacted_export_round_trip_keeps_the_stored_secret() {
        let dir = tempfile::tempdir().unwrap();
        let source = ConfigStore::open(&dir.path().join("a.db")).unwrap();
        provider_table(&source);
        source
            .set_field(
                "runtime.http",
                "proxy_url",
                Value::String("http://p:1".into()),
            )
            .unwrap();
        source
            .set_field(
                "runtime.oauth",
                "gemini_client_secret",
                Value::String("s3cr3t".into()),
            )
            .unwrap();
        let document = source.export(false).unwrap();
        let text = crate::render(&document, crate::ExportFormat::Toml).unwrap();
        assert!(!text.contains("s3cr3t"), "{text}");
        assert!(text.contains(REDACTED));

        let target = ConfigStore::open(&dir.path().join("b.db")).unwrap();
        provider_table(&target);
        target
            .with_conn(|handle| async move {
                let conn = handle.connect().await?;
                conn.execute(
                    "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
                     VALUES ('openai', 'openai', 'old', 'enc-old', 'chatgpt')",
                    (),
                )
                .await?;
                Ok(())
            })
            .unwrap();
        let report = target
            .import(
                &crate::parse(&text, crate::ExportFormat::Toml).unwrap(),
                false,
            )
            .unwrap();
        assert!(report.sections.contains(&"runtime.http".to_string()));
        assert!(report.sections.contains(&"runtime.oauth".to_string()));
        assert_eq!(report.kept_secrets, 0);
        assert_eq!(
            target.resolve("runtime.http", None).unwrap().values["proxy_url"],
            "http://p:1"
        );
        // A placeholder never overwrites a stored secret.
        let kept: String = target
            .with_conn(|handle| async move {
                let conn = handle.connect().await?;
                let row = query_one(
                    &conn,
                    "SELECT api_key FROM providers WHERE name = 'openai'",
                    (),
                )
                .await?
                .expect("a row");
                row.get::<String>(0)
            })
            .unwrap();
        assert_eq!(kept, "enc-old");
        assert!(
            target
                .section("runtime.oauth")
                .unwrap()
                .get("gemini_client_secret")
                .is_none()
        );
    }

    #[test]
    fn export_with_secrets_imports_the_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let source = ConfigStore::open(&dir.path().join("a.db")).unwrap();
        provider_table(&source);
        source
            .set_field(
                "runtime.oauth",
                "gemini_client_secret",
                Value::String("s3cr3t".into()),
            )
            .unwrap();
        let document = source.export(true).unwrap();
        let target = ConfigStore::open(&dir.path().join("b.db")).unwrap();
        provider_table(&target);
        target.import(&document, false).unwrap();
        assert_eq!(
            target.section("runtime.oauth").unwrap()["gemini_client_secret"],
            "s3cr3t"
        );
    }

    #[test]
    fn an_invalid_document_writes_nothing() {
        let store = ConfigStore::open_in_memory().unwrap();
        provider_table(&store);
        let bad = serde_json::json!({
            "providers": [{"name": "x", "api_key": "k"}],
            "sections": {"runtime.agent": {"tool_images": "sometimes"}},
        });
        assert!(store.import(&bad, false).is_err());
        assert!(
            store.export(false).unwrap()["providers"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn replace_drops_fields_the_document_omits() {
        let store = ConfigStore::open_in_memory().unwrap();
        store
            .set_field("runtime.display", "chat_only", Value::Bool(true))
            .unwrap();
        let only_calls =
            serde_json::json!({"sections": {"runtime.display": {"collapse_tool_calls": true}}});
        store.import(&only_calls, true).unwrap();
        let display = store.section("runtime.display").unwrap();
        assert_eq!(display["collapse_tool_calls"], true);
        assert!(display.get("chat_only").is_none());
    }
}
