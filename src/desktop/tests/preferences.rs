//! CHAT-26: upgrading preserves user choices and keeps skill secrets out of preferences.
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;

#[test]
fn setup_imports_only_application_settings_and_preserves_picks() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let profile = home.join(".local/share/saambha/preferences.json");
    fs::create_dir_all(profile.parent().unwrap()).unwrap();
    fs::write(&profile, r#"{"harness":"codex","advanced":{"port":4567}}"#).unwrap();
    fs::write(home.join(".env"), "SKILL_SECRET=private\nSAAMBHA_PORT=9876\nSAAMBHA_HARNESS=claude\nSAAMBHA_CLAUDE_MODEL=opus\nSAAMBHA_AGENT_TIMEOUT=900\n").unwrap();
    fs::create_dir_all(home.join("target/release")).unwrap();
    symlink(env!("CARGO_BIN_EXE_saambha"), home.join("target/release/saambha")).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/migrate-preferences.py");
    let run = |args: &[&str]| Command::new("python3").arg(&script).args(args).current_dir(home)
        .env_clear().env("HOME", home).output().unwrap();
    let preview = run(&["--preview"]);
    assert!(preview.status.success());
    let shell = String::from_utf8(preview.stdout).unwrap();
    assert!(shell.contains("AGENT_TIMEOUT='900'") && shell.contains("HARNESS='codex'"));
    assert!(!shell.contains("private"));
    assert!(home.join(".env").exists());
    assert!(!fs::read_to_string(&profile).unwrap().contains("agent_timeout"));
    assert!(run(&[]).status.success());
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&profile).unwrap()).unwrap();
    assert_eq!(saved, serde_json::json!({
        "harness":"codex", "models":{"claude":"opus"}, "advanced":{"port":4567,"agent_timeout":900}
    }));
    assert!(!home.join(".env").exists());
    assert_eq!(fs::metadata(home.join(".env.pre-preferences")).unwrap().permissions().mode() & 0o777, 0o600);
}
