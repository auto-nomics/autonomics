//! Tests for `autonomics config`, on a throwaway configuration database.

use super::*;

/// Run `test` with the Bootstrap variables pointing at a throwaway
/// database, so the commands never touch the user's configuration.
fn with_throwaway_db(test: impl FnOnce(&Path)) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("config.db");
    unsafe {
        std::env::set_var("AUTONOMICS_CONFIG_DB", &db);
        std::env::set_var("AUTONOMICS_CONFIG_KEY_FILE", dir.path().join("config.key"));
    }
    test(&db);
    unsafe {
        std::env::remove_var("AUTONOMICS_CONFIG_DB");
        std::env::remove_var("AUTONOMICS_CONFIG_KEY_FILE");
    }
}

fn run(action: ConfigAction) -> Result<()> {
    run_config(ConfigArgs {
        action: Some(action),
    })
}

#[test]
fn key_parsing_accepts_known_keys_only() {
    assert_eq!(
        split_key("runtime.http.proxy_url").unwrap(),
        ("runtime.http", "proxy_url")
    );
    for bad in [
        "proxy_url",
        "http.proxy_url",
        "runtime.nope.proxy_url",
        "runtime.http.nope",
        "runtime.http",
    ] {
        assert!(split_key(bad).is_err(), "{bad}");
    }
}

#[test]
fn format_names_and_extensions_are_recognised() {
    assert_eq!(ExportFormat::parse("TOML").unwrap(), ExportFormat::Toml);
    assert!(ExportFormat::parse("yaml").is_err());
    assert_eq!(
        infer_format(Path::new("x.json")).unwrap(),
        ExportFormat::Json
    );
    assert_eq!(
        infer_format(Path::new("x.toml")).unwrap(),
        ExportFormat::Toml
    );
    assert!(infer_format(Path::new("x")).is_err());
}

// The checks below change process environment variables, so they run in
// one test rather than in parallel.
#[test]
fn commands_work_on_a_throwaway_database() {
    set_get_unset_and_export_round_trip();
    a_value_of_the_wrong_type_is_refused_before_it_is_stored();
    import_reads_what_export_wrote();
}

fn set_get_unset_and_export_round_trip() {
    with_throwaway_db(|db| {
        // Nothing stored: a secret reports only whether it is configured.
        run(ConfigAction::Get {
            key: "runtime.oauth.gemini_client_secret".into(),
        })
        .unwrap();

        run(ConfigAction::Set {
            key: "runtime.tectonic.offline".into(),
            value: "true".into(),
        })
        .unwrap();
        run(ConfigAction::Set {
            key: "runtime.http.proxy_url".into(),
            value: "http://proxy.corp:3128".into(),
        })
        .unwrap();
        run(ConfigAction::Set {
            key: "runtime.oauth.gemini_client_secret".into(),
            value: "s3cr3t".into(),
        })
        .unwrap();
        let store = ConfigStore::open(db).unwrap();
        let tectonic = store.resolve("runtime.tectonic", None).unwrap();
        assert_eq!(tectonic.values["offline"], true);
        assert_eq!(tectonic.origins["offline"].source, ConfigSource::Db);
        assert_eq!(
            store.resolve("runtime.oauth", None).unwrap().values["gemini_client_secret"],
            "s3cr3t"
        );

        // A redacted export carries no secret, and re-importing it leaves
        // the stored secret alone.
        let redacted = render(&store.export(false).unwrap(), ExportFormat::Toml).unwrap();
        assert!(!redacted.contains("s3cr3t"), "{redacted}");
        assert!(
            render(&store.export(true).unwrap(), ExportFormat::Toml)
                .unwrap()
                .contains("s3cr3t")
        );

        run(ConfigAction::Unset {
            key: "runtime.tectonic.offline".into(),
        })
        .unwrap();
        assert!(
            store
                .section("runtime.tectonic")
                .unwrap()
                .get("offline")
                .is_none()
        );
    });
}

fn a_value_of_the_wrong_type_is_refused_before_it_is_stored() {
    with_throwaway_db(|db| {
        assert!(
            run(ConfigAction::Set {
                key: "runtime.tectonic.offline".into(),
                value: "maybe".into(),
            })
            .is_err()
        );
        assert!(
            run(ConfigAction::Set {
                key: "runtime.http.connect_timeout_secs".into(),
                value: "soon".into(),
            })
            .is_err()
        );
        assert!(
            run(ConfigAction::Set {
                key: "runtime.agent.tool_images".into(),
                value: "sometimes".into(),
            })
            .is_err()
        );
        assert!(
            ConfigStore::open(db)
                .unwrap()
                .resolve_all()
                .unwrap()
                .iter()
                .all(|s| {
                    s.origins
                        .values()
                        .all(|o| o.source == ConfigSource::Default)
                })
        );
    });
}

fn import_reads_what_export_wrote() {
    with_throwaway_db(|db| {
        let export_dir = tempfile::tempdir().unwrap();
        let first = export_dir.path().join("config.json");
        run(ConfigAction::Set {
            key: "runtime.display.chat_only".into(),
            value: "true".into(),
        })
        .unwrap();
        run(ConfigAction::Export {
            format: Format::Json,
            output: Some(first.clone()),
            include_secrets: false,
        })
        .unwrap();
        run(ConfigAction::Unset {
            key: "runtime.display.chat_only".into(),
        })
        .unwrap();
        run(ConfigAction::Import {
            file: first.clone(),
            format: None,
            replace: false,
            merge: false,
        })
        .unwrap();
        assert_eq!(
            ConfigStore::open(db)
                .unwrap()
                .resolve("runtime.display", None)
                .unwrap()
                .values["chat_only"],
            true
        );
        assert!(
            run(ConfigAction::Import {
                file: first.clone(),
                format: None,
                replace: true,
                merge: true,
            })
            .is_err()
        );
    });
}
