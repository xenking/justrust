#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn local_refusal_prevents_cargo_and_slot_writes() {
    let root = std::env::temp_dir().join(format!("justrust-admission-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let fixture = Fixture(root);
    let root = &fixture.0;
    let cargo = root.join("cargo-fixture");
    fs::write(
        &cargo,
        r#"#!/bin/sh
if [ "$1" = metadata ]; then
    printf '{"target_directory":"%s/config-target","build_directory":"%s/build-dir"}' "$PWD" "$PWD"
else
    touch cargo-started
fi
"#,
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let helper = root.join("admission.py");
    fs::write(
        &helper,
        r#"import pathlib, sys
assert '--agent' in sys.argv and '--agent-arg=check' in sys.argv
assert '--agent-arg=fixture' in sys.argv
assert '--path' in sys.argv and str(pathlib.Path.cwd() / 'selected-target') in sys.argv
assert str(pathlib.Path.cwd() / 'build-dir') in sys.argv
print('fixture refusal', file=sys.stderr)
sys.exit(75)
"#,
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_justrust"))
        .current_dir(root)
        .args(["check", "--target-dir", "selected-target", "-p", "fixture"])
        .env("JUSTRUST_HOME", root.join("home"))
        .env("JUSTRUST_BUILD_ADMISSION", helper)
        .env("JUSTRUST_REAL_CARGO", cargo)
        .env("JUSTRUST_REMOTE", "off")
        .env("JUSTRUST_LOCAL_REASON", "disk admission integration test")
        .env("JUSTRUST_TOOLCHAIN", "system")
        .env("JUSTRUST_BUILDD", "0")
        .env("JUSTRUST_NO_TELEMETRY", "1")
        .env("JUSTRUST_NO_UPDATE", "1")
        .env_remove("JUSTRUST_REMOTE_REQUIRED")
        .env_remove("JUSTRUST_RUN_DIR")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(75), "{stderr}");
    assert!(stderr.contains("fixture refusal"), "{stderr}");
    assert!(!root.join("cargo-started").exists());
    assert!(!root.join("selected-target").exists());
    assert!(!root.join("build-dir").exists());
}
