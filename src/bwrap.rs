//! The Cargo binary is a Linux argv adapter over the vendored bubblewrap C
//! sources. Do not execute the build script or link an ambient bwrap program.
use super::{Selection, array, context_ids::parse, inside, package_contract as contract, string};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{
    fs,
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
};

pub(super) const PACKAGE: &str = "codex-bwrap";
const CHECKSUMS: &str = include_str!("bwrap.sha256");
const MANIFEST: &str = include_str!("bwrap_package.blood.in");

fn same_source(actual: &str, expected: &str) -> Result<(), String> {
    // Keep the bwrap_available branch and both unsupported branches in
    // the contract: Cargo's build-time cfg isn't part of rustc --print cfg.
    if parse(actual)?.into_token_stream().to_string()
        != parse(expected)?.into_token_stream().to_string()
    {
        return Err("bubblewrap source contract changed".into());
    }
    Ok(())
}

fn verified(dir: &Path) -> io::Result<()> {
    let mut child = Command::new("/usr/bin/sha256sum")
        .args(["--check", "--strict", "--status", "-"])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .spawn()?;
    let written = child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(CHECKSUMS.as_bytes());
    let status = child.wait()?;
    written?;
    if !status.success() {
        return Err(io::Error::other(
            "bubblewrap C sources differ from the pinned revision",
        ));
    }
    Ok(())
}

pub(super) fn translate(
    root: &Path,
    pkg: &Value,
    target: &Target,
    ns: &str,
    mode: Selection<'_>,
) -> Result<String, String> {
    if !target.dependency(
        "cfg(all(target_os = \"linux\", target_pointer_width = \"64\"))",
        "",
    )? {
        return Err("codex-bwrap requires 64-bit Linux".into());
    }
    match mode {
        Selection::All | Selection::Executable(None | Some("bwrap")) => (),
        Selection::Library => return Err("codex-bwrap is a binary".into()),
        Selection::Executable(Some(_)) => return Err("expected the bwrap binary".into()),
    }
    if std::env::var_os("CODEX_SKIP_BWRAP_BUILD").is_some()
        || std::env::var_os("CODEX_BWRAP_SOURCE_DIR").is_some()
    {
        return Err("only the enabled vendored bubblewrap build is supported".into());
    }
    let dir = root.join("bwrap");
    if inside(root, string(pkg, "manifest_path")?)? != dir.join("Cargo.toml") {
        return Err("unexpected bubblewrap manifest".into());
    }
    let units = array(pkg, "targets")?;
    if units.len() != 2 {
        return Err("changed bubblewrap target set".into());
    }
    for (kind, name, path, reference) in [
        (
            "custom-build",
            "build-script-build",
            "build.rs",
            include_str!("bwrap_build.rs.in"),
        ),
        (
            "bin",
            "bwrap",
            "src/main.rs",
            include_str!("bwrap_entry.rs.in"),
        ),
    ] {
        let unit = units
            .iter()
            .find(|t| t["kind"] == serde_json::json!([kind]) && t["name"] == name)
            .ok_or("missing bubblewrap target")?;
        if !unit["required-features"].is_null()
            || inside(&dir, string(unit, "src_path")?)? != dir.join(path)
        {
            return Err("unexpected bubblewrap source".into());
        }
        same_source(&contract::read(&dir, path)?, reference)?;
    }
    let mut entries = array(pkg, "dependencies")?.to_vec();
    for dep in &mut entries {
        if matches!(string(dep, "name")?, "cc" | "pkg-config") {
            if dep["kind"] != "build" {
                return Err("expected bubblewrap build dependency".into());
            }
            dep["kind"] = Value::Null;
        }
    }
    contract::dependencies(
        &entries,
        &[
            ("libc", true, &[]),
            ("cc", true, &[]),
            ("pkg-config", true, &[]),
        ],
    )?;
    verified(&root.join("vendor/bubblewrap")).map_err(|e| e.to_string())?;
    let mut code = include_str!("bwrap.blood").replace("@SELF@", ns);
    if matches!(mode, Selection::Executable(_)) {
        code.push_str("\npub fn main() -> u8 needs { std.sys.Env } {\n    provide { Bubblewrap } { run_cli() }\n}\n");
    }
    Ok(code)
}

pub(crate) fn stage(root: &Path, stage: &Path) -> io::Result<String> {
    let source = root.join("vendor/bubblewrap");
    let dest = stage.join("native");
    fs::create_dir(&dest)?;
    for line in CHECKSUMS.lines() {
        let (_, file) = line
            .split_once("  ")
            .ok_or_else(|| io::Error::other("bad native file list"))?;
        let path = source.join(file);
        let meta = path.symlink_metadata()?;
        if !meta.is_file() || meta.len() > 1 << 20 {
            return Err(io::Error::other("unexpected bubblewrap source file"));
        }
        fs::copy(path, dest.join(file))?;
    }
    // Check the actual private build inputs, not just the original paths.
    verified(&dest)?;
    fs::write(
        dest.join("config.h"),
        "#pragma once\n#define PACKAGE_STRING \"bubblewrap built for Codex\"\n",
    )?;
    Ok(MANIFEST.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guard_all_cfg_branches_and_native_sources() {
        let src = include_str!("bwrap_entry.rs.in");
        same_source(src, src).unwrap();
        assert!(same_source(&src.replace("bwrap_main(", "changed("), src).is_err());
        assert!(same_source(&src.replace("only supported", "not supported"), src).is_err());
        assert_eq!(CHECKSUMS.lines().count(), 7);
        for line in CHECKSUMS.lines() {
            let (digest, file) = line.split_once("  ").unwrap();
            assert_eq!(digest.len(), 64);
            assert!(!file.contains('/'));
            if file.ends_with(".c") {
                assert!(MANIFEST.contains(&format!("native/{file}")));
            }
        }
    }
}
