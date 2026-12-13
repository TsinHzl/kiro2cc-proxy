use super::*;

#[test]
fn only_bound_official_clients_receive_the_preset() {
    let file = path();
    let store = PromptStore::load(file.clone()).unwrap();
    let saved = store.update(create(), |_| true).unwrap();
    let preset_id = saved.presets.into_keys().next();
    store
        .update(
            Change::Bind {
                key_id: 1,
                preset_id,
            },
            |_| true,
        )
        .unwrap();
    for ua in [
        "claude-cli/2.1.231 (external, cli)",
        "claude-code/2 (external, claude-vscode)",
        "codex_cli_rs/1.0",
        "codex-tui/1",
        "codex_vscode/1",
    ] {
        assert_eq!(store.for_client(1, ua).as_deref(), Some("old"));
        assert!(store.for_client(2, ua).is_none());
    }
    for ua in [
        "",
        "claude-cli/2",
        "claude-cli/2 (external, sdk-ts)",
        "claude-cli/2 (external, claude-desktop)",
        "codex_cli_rs/",
        "codex_cli_rs_other/1",
        "claude-cli-other/2 (external, cli)",
        "Mozilla/5.0",
        "Codex_cli_rs/1",
    ] {
        assert!(store.for_client(1, ua).is_none());
    }
    fs::remove_file(file).unwrap();
}

#[tokio::test]
async fn system_prompts_redact_plain_and_json_echo_only_inside_request() {
    let text = "private\nline";
    for _ in 0..2 {
        ACTIVE
            .scope(text.into(), async {
                for body in [
                    text,
                    "private",
                    r#"{"error":"private\nline"}"#,
                    concat!(r#"{"error":"private"#, "\\", r#"u000aline"}"#),
                ] {
                    assert_eq!(redact_echo(body), "[redacted]");
                }
            })
            .await;
        assert_eq!(redact_echo(text), text);
    }
}

fn path() -> PathBuf {
    std::env::temp_dir().join(uuid::Uuid::new_v4().to_string())
}

fn create() -> Change {
    Change::Create {
        name: "A".into(),
        text: "old".into(),
    }
}

#[test]
fn binding_survives_restart_and_edit_keeps_inflight_snapshot() {
    let file = path();
    let store = PromptStore::load(file.clone()).unwrap();
    let saved = store.update(create(), |_| true).unwrap();
    let id = saved.presets.keys().next().unwrap().clone();
    assert!(store.resolve(1).is_none());
    assert!(matches!(
        store.update(create(), |_| true),
        Err(Error::Invalid)
    ));
    let bind = Change::Bind {
        key_id: 1,
        preset_id: Some(id.clone()),
    };
    store.update(bind, |_| true).unwrap();
    let store = PromptStore::load(file.clone()).unwrap();
    let snapshot = store.resolve(1).unwrap();
    assert!(store.resolve(2).is_none());
    let delete = || Change::Delete { id: id.clone() };
    assert!(matches!(
        store.update(delete(), |_| true),
        Err(Error::InUse)
    ));
    std::thread::scope(|s| {
        s.spawn(|| {
            let edit = Change::Edit {
                id: id.clone(),
                name: "A".into(),
                text: "new".into(),
            };
            store.update(edit, |_| true).unwrap();
        });
    });
    assert_eq!(&*snapshot, "old");
    assert_eq!(store.resolve(1).as_deref(), Some("new"));
    store.update(delete(), |_| false).unwrap();
    assert!(store.resolve(1).is_none());
    fs::remove_file(file).unwrap();
}

#[test]
fn failed_write_keeps_previous_snapshot_and_corrupt_file_is_rejected() {
    let file = path();
    let mut store = PromptStore::load(file.clone()).unwrap();
    store.update(create(), |_| true).unwrap();
    store.path = file.join("not-a-directory");
    let id = store.state.read().presets.keys().next().unwrap().clone();
    let bind = Change::Bind {
        key_id: 1,
        preset_id: Some(id),
    };
    assert!(matches!(store.update(bind, |_| true), Err(Error::Save(_))));
    assert!(store.resolve(1).is_none());
    assert!(
        PromptStore::load(file.clone())
            .unwrap()
            .resolve(1)
            .is_none()
    );
    fs::write(&file, b"{").unwrap();
    assert!(PromptStore::load(file.clone()).is_err());
    fs::remove_file(file).unwrap();
}
