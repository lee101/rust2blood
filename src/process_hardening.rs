//! Translate codex-process-hardening against its target-specific OS contract.
use super::context_ids::parse;
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{fs, path::Path};

pub const PACKAGE: &str = "codex-process-hardening";
const SOURCE: &str = include_str!("process_hardening.rs.in");

fn dependencies(deps: &[Value]) -> bool {
    let prod: Vec<&Value> = deps.iter().filter(|d| d["kind"] != "dev").collect();
    prod.len() == 1
        && prod[0]["name"] == "libc"
        && prod[0]["source"] == "registry+https://github.com/rust-lang/crates.io-index"
        && prod[0]["kind"].is_null()
        && prod[0]["rename"].is_null()
        && prod[0]["target"].is_null()
        && prod[0]["optional"] == false
        && prod[0]["uses_default_features"] == true
        && prod[0]["req"]
            .as_str()
            .is_some_and(|v| v.starts_with("^0.2."))
        && prod[0]["features"] == serde_json::json!([])
}

fn target_call(target: &Target) -> Result<&'static str, String> {
    if target.dependency("cfg(target_os=\"macos\")", "")? {
        Ok("pre_main_hardening_macos()")
    } else if target.dependency("cfg(any(target_os=\"linux\",target_os=\"android\"))", "")? {
        Ok("pre_main_hardening_linux()")
    } else if target.dependency("cfg(any(target_os=\"freebsd\",target_os=\"openbsd\"))", "")? {
        Ok("pre_main_hardening_bsd()")
    } else if target.dependency("cfg(windows)", "")? {
        Ok("pre_main_hardening_windows()")
    } else {
        Err("unsupported process hardening target".into())
    }
}

fn check(target: &Target, src: &str) -> Result<&'static str, String> {
    let call = target_call(target)?;
    let mut file = parse(src)?;
    let mut reference = parse(SOURCE)?;
    target.resolve(&mut file)?;
    target.resolve(&mut reference)?;
    if file.into_token_stream().to_string() != reference.into_token_stream().to_string() {
        return Err("unsupported process hardening policy".into());
    }
    Ok(call)
}

pub fn translate(src: &Path, target: &Target, ns: &str, deps: &[Value]) -> Result<String, String> {
    if !dependencies(deps) {
        return Err("unsupported process hardening dependencies".into());
    }
    let text = fs::read_to_string(src).map_err(|e| e.to_string())?;
    let call = check(target, &text)?;
    Ok(format!(
        "namespace {ns}\n\n{}",
        include_str!("process_hardening.blood").replace("@TARGET_CALL@", call)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_all_supported_targets_and_rejects_drift() {
        for (cfg, expected) in [
            (
                "unix\ntarget_os=\"macos\"\ntarget_arch=\"aarch64\"\ntarget_pointer_width=\"64\"",
                "pre_main_hardening_macos()",
            ),
            (
                "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
                "pre_main_hardening_linux()",
            ),
            (
                "unix\ntarget_os=\"freebsd\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
                "pre_main_hardening_bsd()",
            ),
            (
                "windows\ntarget_os=\"windows\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
                "pre_main_hardening_windows()",
            ),
        ] {
            let target = Target::parse(cfg).unwrap();
            assert_eq!(check(&target, SOURCE).unwrap(), expected);
        }
        let macos = Target::parse(
            "unix\ntarget_os=\"macos\"\ntarget_arch=\"aarch64\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        assert!(check(&macos, &SOURCE.replace("DYLD_", "LD_")).is_err());
        assert!(check(&macos, &SOURCE.replace("PT_DENY_ATTACH", "PT_ATTACH")).is_err());
        let linux = Target::parse(
            "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        assert!(check(&linux, &SOURCE.replace("PR_SET_DUMPABLE", "PR_GET_DUMPABLE")).is_err());
    }
}
