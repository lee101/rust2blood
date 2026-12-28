//! Bind the Unix production branch to Blood's native nonblocking sockets.
use super::{context_ids::parse, inside};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{fs, path::Path};

pub const PACKAGE: &str = "codex-uds";
const ROOT: &str = include_str!("uds.rs.in");
const DIRECTORY: &str = include_str!("uds_directory.rs.in");

fn dependencies(deps: &[Value]) -> bool {
    deps.len() == 2
        && deps.iter().all(|d| {
            d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                && d["kind"].is_null()
                && d["rename"].is_null()
                && d["target"].is_null()
                && d["optional"] == false
                && d["uses_default_features"] == true
        })
        && deps.iter().any(|d| {
            d["name"] == "tokio"
                && d["req"] == "^1"
                && d["features"] == serde_json::json!(["fs", "net", "rt"])
        })
        && deps.iter().any(|d| {
            d["name"] == "libc"
                && d["req"].as_str().is_some_and(|v| v.starts_with("^0.2."))
                && d["features"] == serde_json::json!([])
        })
}

fn check(target: &Target, src: &str, directory: &str) -> Result<(), String> {
    if !target.dependency(
        "cfg(all(unix,not(windows),any(target_os=\"linux\",target_os=\"macos\")))",
        "",
    )? {
        return Err("unsupported Unix socket platform".into());
    }
    for (input, expected) in [(src, ROOT), (directory, DIRECTORY)] {
        let mut file = parse(input)?;
        let mut reference = parse(expected)?;
        target.resolve(&mut file)?;
        target.resolve(&mut reference)?;
        if file.into_token_stream().to_string() != reference.into_token_stream().to_string() {
            return Err("unsupported socket operation or directory policy".into());
        }
    }
    Ok(())
}

pub fn translate(src: &Path, target: &Target, ns: &str, deps: &[Value]) -> Result<String, String> {
    if !dependencies(deps) {
        return Err("unsupported socket dependencies".into());
    }
    let folder = src.parent().ok_or("missing socket module directory")?;
    let path = inside(
        folder,
        folder
            .join("daemon_directory.rs")
            .to_str()
            .ok_or("non UTF-8 socket module path")?,
    )?;
    if folder.join("daemon_directory/mod.rs").exists() {
        return Err("ambiguous daemon socket module".into());
    }
    let read = |p: &Path| fs::read_to_string(p).map_err(|e| e.to_string());
    check(target, &read(src)?, &read(&path)?)?;
    Ok(format!("namespace {ns}\n\n{}", include_str!("uds.blood")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_platform_and_permission_checks() {
        for os in ["linux", "macos"] {
            let target = Target::parse(&format!(
                "unix\ntarget_os=\"{os}\"\ntarget_arch=\"aarch64\"\ntarget_pointer_width=\"64\""
            ))
            .unwrap();
            check(&target, ROOT, DIRECTORY).unwrap();
            for (old, new) in [
                ("0o700", "0o755"),
                ("symlink_metadata", "metadata"),
                ("geteuid", "getuid"),
                ("/tmp", "/var/tmp"),
            ] {
                assert!(check(&target, ROOT, &DIRECTORY.replace(old, new)).is_err());
            }
            for (old, new) in [
                ("InvalidInput", "PermissionDenied"),
                ("poll_shutdown", "poll_flush"),
                ("is_socket", "is_file"),
                ("0o700", "0o777"),
            ] {
                assert!(check(&target, &ROOT.replace(old, new), DIRECTORY).is_err());
            }
        }
        let win = Target::parse(
            "windows\ntarget_os=\"windows\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        assert!(check(&win, ROOT, DIRECTORY).is_err());
    }
}
