//! Hand a local build to the host admission helper before Cargo or slot writes.

use anyhow::{Context, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, exit};

use crate::record::Options;

pub(crate) const RESUME_ARG: &str = "__admitted-local";
const LEASE_FD: &str = "JCODE_BUILD_LEASE_FD";
const HELPER: &str = "JUSTRUST_BUILD_ADMISSION";

fn helper() -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os(HELPER) {
        return Some(PathBuf::from(configured));
    }
    let installed = dirs::home_dir()?.join(".local/libexec/jcode-build-admission.py");
    installed.is_file().then_some(installed)
}

pub(crate) fn admit_local(args: &[OsString], opts: Options) {
    if args
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| matches!(arg.to_str(), Some("-h" | "--help" | "-V" | "--version")))
    {
        return;
    }
    let Some(helper) = helper() else { return };
    let Err(error) = exec_helper(&helper, args, opts);
    eprintln!("build admission blocked: justrust: {error:#}");
    exit(75);
}

fn exec_helper(
    helper: &Path,
    args: &[OsString],
    opts: Options,
) -> Result<std::convert::Infallible> {
    anyhow::ensure!(
        helper.is_file(),
        "helper is not a file: {}",
        helper.display()
    );
    let cwd = std::env::current_dir()?;
    let resolved = crate::slots::build_storage(&cwd, args)?;
    let bootstrap = resolved.is_none();
    let storage = match resolved {
        Some(paths) => Vec::from(paths),
        None => crate::slots::bootstrap_build_paths(&cwd, args)?,
    };
    let mut cmd = admission_command(helper, &cwd, args, bootstrap)?;
    for path in storage {
        cmd.arg("--path").arg(path);
    }
    cmd.arg("--")
        .arg(std::env::current_exe()?)
        .arg(RESUME_ARG)
        .arg(if bootstrap { "bootstrap" } else { "resolved" })
        .arg(if opts.agent { "agent" } else { "cargo" })
        .arg(opts.max_warnings.to_string())
        .arg(crate::route::local_reason().unwrap_or_default())
        .args(args);
    Err(crate::sys::exec(&mut cmd))
        .with_context(|| format!("starting python3 {}", helper.display()))
}

fn admission_command(
    helper: &Path,
    cwd: &Path,
    args: &[OsString],
    bootstrap: bool,
) -> Result<Command> {
    let subcommand = crate::record::subcommand(args).unwrap_or_default();
    let mut cmd = Command::new("python3");
    cmd.arg("-S").arg(helper).args([
        "--owner",
        &format!("justrust {subcommand} ({})", cwd.display()),
        "--agent",
    ]);
    if bootstrap {
        // Without verified paths no package can qualify as warm. Keep the
        // general cold build budget, or the full release budget.
        if matches!(
            crate::slots::profile_dir(args)
                .file_name()
                .and_then(|p| p.to_str()),
            Some("release" | "release-lto")
        ) || matches!(subcommand.as_str(), "bench" | "zigbuild")
        {
            cmd.arg("--agent-arg=--release");
        }
    } else {
        for arg in args {
            let mut option = OsString::from("--agent-arg=");
            option.push(arg);
            cmd.arg(option);
        }
    }
    cmd.arg("--aux-path").arg(crate::paths::home()?);
    if let Some(path) = crate::depcache::cache_dir() {
        cmd.arg("--aux-path").arg(path);
    }
    Ok(cmd)
}

pub(crate) fn verify_bootstrap_storage(args: &[OsString]) {
    let result = (|| -> Result<()> {
        let cwd = std::env::current_dir()?;
        let Some(storage) = crate::slots::build_storage(&cwd, args)? else {
            // Keep the cold lease and let Cargo report its own manifest or
            // toolchain error if metadata still does not resolve.
            return Ok(());
        };
        let helper = helper().context("missing disk admission helper after toolchain bootstrap")?;
        let mut cmd = admission_command(&helper, &cwd, args, true)?;
        cmd.arg("--check-inherited");
        for path in storage {
            cmd.arg("--path").arg(path);
        }
        let status = cmd
            .status()
            .context("checking bootstrapped Cargo storage")?;
        if !status.success() {
            exit(status.code().unwrap_or(75));
        }
        Ok(())
    })();
    if let Err(error) = result {
        eprintln!("build admission blocked: justrust: {error:#}");
        exit(75);
    }
}

pub(crate) fn resume() -> ! {
    let mut args = std::env::args_os().skip(2);
    let storage = args.next();
    let mode = args.next();
    let warnings = args.next().and_then(|x| x.to_str()?.parse().ok());
    let reason = args.next().and_then(|x| x.into_string().ok());
    if let (
        Some(storage @ ("bootstrap" | "resolved")),
        Some(mode @ ("agent" | "cargo")),
        Some(max_warnings),
        Some(reason),
        Some(_),
    ) = (
        storage.as_deref().and_then(|s| s.to_str()),
        mode.as_deref().and_then(|m| m.to_str()),
        warnings,
        reason,
        std::env::var_os(LEASE_FD),
    ) {
        crate::route::restore_local_reason(reason);
        crate::telemetry::install_panic_hook();
        crate::record::run_local(
            args.collect(),
            Options {
                agent: mode == "agent",
                max_warnings,
            },
            storage == "bootstrap",
        );
    }
    eprintln!("build admission blocked: missing local build lease");
    exit(75)
}
