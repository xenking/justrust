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

fn executable(path: &std::path::Path, script: &str) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn metadata_failure_reaches_the_pinned_toolchain_bootstrap_after_admission() {
    let root = Fixture(std::env::temp_dir().join(format!(
        "justrust-admission-bootstrap-{}",
        std::process::id()
    )));
    fs::create_dir(&root.0).unwrap();
    let root = root.0.canonicalize().unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='0.1.0'\n",
    )
    .unwrap();
    let old_cargo = root.join("old-cargo");
    executable(
        &old_cargo,
        "#!/bin/sh\necho 'manifest requires a newer Cargo' >&2\nexit 101\n",
    );
    let helper = root.join("admission.py");
    fs::write(
        &helper,
        r#"import os, pathlib, sys
args = sys.argv[1:]
cwd = pathlib.Path.cwd()
for name in ('output', 'env-build', 'home'):
    assert str(cwd / name) in args, args
assert '--agent' in args and not any(a.startswith('--agent-arg=-p') for a in args), args
pathlib.Path('helper-ran').touch()
os.environ['JCODE_BUILD_LEASE_FD'] = '9'
command = args[args.index('--')+1:]
os.execv(command[0], command)
"#,
    )
    .unwrap();

    for (label, cargo) in [("missing", root.join("no-cargo")), ("old", old_cargo)] {
        let out = Command::new(env!("CARGO_BIN_EXE_justrust"))
            .current_dir(&root)
            .args(["check", "-p", "fixture", "--target-dir=output"])
            .env("CARGO_BUILD_BUILD_DIR", "env-build")
            .env("JUSTRUST_HOME", root.join("home"))
            .env("JUSTRUST_BUILD_ADMISSION", &helper)
            .env("JUSTRUST_REAL_CARGO", cargo)
            .env("JUSTRUST_REMOTE", "off")
            .env("JUSTRUST_LOCAL_REASON", "disk admission bootstrap fixture")
            .env("JUSTRUST_TOOLCHAIN", "1.99.987")
            .env("JUSTRUST_TOOLCHAIN_REQUIRED", "1")
            .env("JUSTRUST_TOOLCHAIN_AUTO_INSTALL", "0")
            .env("JUSTRUST_BUILDD", "0")
            .env("JUSTRUST_NO_TELEMETRY", "1")
            .env("JUSTRUST_NO_UPDATE", "1")
            .env_remove("JUSTRUST_DISABLE")
            .env_remove("JUSTRUST_REMOTE_REQUIRED")
            .env_remove("JUSTRUST_RUN_DIR")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{label}: {stderr}");
        assert!(stderr.contains("toolchain required"), "{label}: {stderr}");
        assert!(root.join("helper-ran").is_file(), "{label}: {stderr}");
        fs::remove_file(root.join("helper-ran")).unwrap();
    }
}

#[test]
fn resolved_bootstrap_paths_are_checked_before_cargo_runs() {
    let fixture = Fixture(
        std::env::temp_dir().join(format!("justrust-admission-recheck-{}", std::process::id())),
    );
    fs::create_dir(&fixture.0).unwrap();
    let root = fixture.0.canonicalize().unwrap();
    let cargo = root.join("cargo-fixture");
    executable(
        &cargo,
        r#"#!/bin/sh
if [ "$1" = metadata ]; then
    test -f admitted || exit 101
    printf '{"target_directory":"%s/actual-target","build_directory":"%s/actual-build"}' "$PWD" "$PWD"
else
    touch cargo-started
fi
"#,
    );
    let helper = root.join("admission.py");
    fs::write(
        &helper,
        r#"import os, pathlib, sys
args = sys.argv[1:]
if '--check-inherited' in args:
    cwd = pathlib.Path.cwd()
    assert str(cwd / 'actual-target') in args and str(cwd / 'actual-build') in args, args
    print('new filesystem not in bootstrap lease', file=sys.stderr)
    sys.exit(75)
pathlib.Path('admitted').touch()
os.environ['JCODE_BUILD_LEASE_FD'] = '9'
command = args[args.index('--')+1:]
os.execv(command[0], command)
"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_justrust"))
        .current_dir(&root)
        .args(["check", "-p", "fixture"])
        .env("JUSTRUST_HOME", root.join("home"))
        .env("JUSTRUST_BUILD_ADMISSION", helper)
        .env("JUSTRUST_REAL_CARGO", cargo)
        .env("JUSTRUST_REMOTE", "off")
        .env(
            "JUSTRUST_LOCAL_REASON",
            "disk admission bootstrap recheck fixture",
        )
        .env("JUSTRUST_TOOLCHAIN", "system")
        .env("JUSTRUST_DISABLE", "1")
        .env("JUSTRUST_BUILDD", "0")
        .env("JUSTRUST_NO_TELEMETRY", "1")
        .env("JUSTRUST_NO_UPDATE", "1")
        .env_remove("JUSTRUST_TOOLCHAIN_REQUIRED")
        .env_remove("JUSTRUST_REMOTE_REQUIRED")
        .env_remove("JUSTRUST_RUN_DIR")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(75), "{stderr}");
    assert!(
        stderr.contains("new filesystem not in bootstrap lease"),
        "{stderr}"
    );
    assert!(!root.join("cargo-started").exists());
}

#[test]
fn successful_system_metadata_does_not_skip_selected_cargo_storage_check() {
    let fixture = Fixture(std::env::temp_dir().join(format!(
        "justrust-admission-selected-cargo-{}",
        std::process::id()
    )));
    fs::create_dir(&fixture.0).unwrap();
    let root = fixture.0.canonicalize().unwrap();
    let system = root.join("system-cargo");
    executable(
        &system,
        "#!/bin/sh\ntouch system-metadata\nprintf '{\"target_directory\":\"%s/target\"}' \"$PWD\"\n",
    );
    let toolchain = root.join("home/toolchains/1.99.987");
    fs::create_dir_all(toolchain.join("bin")).unwrap();
    executable(&toolchain.join("bin/rustc"), "#!/bin/sh\nexit 0\n");
    executable(
        &toolchain.join("bin/cargo"),
        r#"#!/bin/sh
if [ "$1" = metadata ]; then
    printf '{"target_directory":"%s/target","build_directory":"%s/other-filesystem"}' "$PWD" "$PWD"
else
    touch build-started
fi
"#,
    );
    let helper = root.join("admission.py");
    fs::write(
        &helper,
        r#"import os, pathlib, sys
args = sys.argv[1:]
cwd = pathlib.Path.cwd()
assert (cwd / 'system-metadata').exists(), args
if '--check-inherited' in args:
    assert str(cwd / 'other-filesystem') in args, args
    print('selected Cargo storage is not in the lease', file=sys.stderr)
    sys.exit(75)
assert str(cwd / 'target') in args and str(cwd / 'other-filesystem') not in args, args
# Simulate the pin becoming available between the preliminary probe and build selection.
import json
(cwd / 'home/toolchains/1.99.987/justrust-toolchain.json').write_text(json.dumps({
    'id': '1.99.987', 'manifest_date': '', 'manifest_sha256': '', 'rustc_version': '',
    'components': [], 'installed_at': 1, 'install_secs': 0,
}))
os.environ['JCODE_BUILD_LEASE_FD'] = '9'
command = args[args.index('--')+1:]
os.execv(command[0], command)
"#,
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_justrust"));
    command
        .current_dir(&root)
        .args(["check", "-p", "fixture"])
        .env("JUSTRUST_HOME", root.join("home"))
        .env("JUSTRUST_BUILD_ADMISSION", helper)
        .env("JUSTRUST_REAL_CARGO", system)
        .env("JUSTRUST_REMOTE", "off")
        .env("JUSTRUST_LOCAL_REASON", "disk admission selection fixture")
        .env("JUSTRUST_TOOLCHAIN", "1.99.987")
        .env("JUSTRUST_TOOLCHAIN_REQUIRED", "1")
        .env("JUSTRUST_TOOLCHAIN_AUTO_INSTALL", "0")
        .env("JUSTRUST_BUILDD", "0")
        .env("JUSTRUST_NO_TELEMETRY", "1")
        .env("JUSTRUST_NO_UPDATE", "1")
        .env_remove("JUSTRUST_REMOTE_REQUIRED")
        .env_remove("JUSTRUST_RUN_DIR");
    for disabled in ["0", "1"] {
        let out = command.env("JUSTRUST_DISABLE", disabled).output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(75), "{disabled}: {stderr}");
        assert!(
            stderr.contains("selected Cargo storage is not in the lease"),
            "{disabled}: {stderr}"
        );
        assert!(!root.join("build-started").exists());
        fs::remove_file(toolchain.join("justrust-toolchain.json")).unwrap();
        fs::remove_file(root.join("system-metadata")).unwrap();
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
