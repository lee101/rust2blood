//! Translate codex-utils-sleep-inhibitor against its cross-platform contract.
use super::{context_ids::parse, inside, string};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{fs, path::Path};

pub const PACKAGE: &str = "codex-utils-sleep-inhibitor";
const LIB: &str = include_str!("sleep_inhibitor.rs.in");

fn active_dependencies(target: &Target, deps: &[Value]) -> Result<Vec<String>, String> {
    let registry = "registry+https://github.com/rust-lang/crates.io-index";
    let mut names = Vec::new();
    for d in deps.iter().filter(|d| d["kind"] != "dev") {
        if !d["kind"].is_null()
            || !d["rename"].is_null()
            || d["optional"] != false
            || d["uses_default_features"] != true
            || d["source"] != registry
        {
            return Err("unsupported sleep inhibitor dependency configuration".into());
        }
        if let Some(cfg) = d["target"].as_str()
            && !target.dependency(cfg, "")?
        {
            continue;
        }
        let name = string(d, "name")?;
        let req = string(d, "req")?;
        let features = &d["features"];
        let ok = match name {
            "tracing" => req.starts_with("^0.1.") && features == &serde_json::json!([]),
            "core-foundation" => req.starts_with("^0.9") && features == &serde_json::json!([]),
            "libc" => req.starts_with("^0.2.") && features == &serde_json::json!([]),
            "windows-sys" => {
                features
                    == &serde_json::json!([
                        "Win32_Foundation",
                        "Win32_System_Power",
                        "Win32_System_SystemServices",
                        "Win32_System_Threading"
                    ])
            }
            _ => false,
        };
        if !ok {
            return Err(format!("unsupported sleep inhibitor dependency {name}"));
        }
        names.push(name.to_string());
    }
    names.sort();
    Ok(names)
}

fn check(target: &Target, src: &str) -> Result<(), String> {
    let mut file = parse(src)?;
    let mut reference = parse(LIB)?;
    target.resolve(&mut file)?;
    target.resolve(&mut reference)?;
    if file.into_token_stream().to_string() != reference.into_token_stream().to_string() {
        return Err("unsupported sleep inhibitor state machine".into());
    }
    Ok(())
}

pub fn translate(src: &Path, target: &Target, ns: &str, deps: &[Value]) -> Result<String, String> {
    let active = active_dependencies(target, deps)?;
    let expected: Vec<&str> = if target.dependency("cfg(target_os=\"macos\")", "")? {
        vec!["core-foundation", "tracing"]
    } else if target.dependency("cfg(target_os=\"linux\")", "")? {
        vec!["libc", "tracing"]
    } else if target.dependency("cfg(target_os=\"windows\")", "")? {
        vec!["tracing", "windows-sys"]
    } else {
        vec!["tracing"]
    };
    if active != expected {
        return Err("missing sleep inhibitor dependencies".into());
    }
    let dir = src.parent().ok_or("missing sleep inhibitor directory")?;
    let platform_file = if target.dependency("cfg(target_os=\"macos\")", "")? {
        "macos.rs"
    } else if target.dependency("cfg(target_os=\"linux\")", "")? {
        "linux_inhibitor.rs"
    } else if target.dependency("cfg(target_os=\"windows\")", "")? {
        "windows_inhibitor.rs"
    } else {
        "dummy.rs"
    };
    let platform_path = inside(
        dir,
        dir.join(platform_file)
            .to_str()
            .ok_or("non-UTF8 sleep inhibitor platform path")?,
    )?;
    let platform_text = fs::read_to_string(platform_path).map_err(|e| e.to_string())?;
    let _ = parse(&platform_text)?;
    let text = fs::read_to_string(src).map_err(|e| e.to_string())?;
    check(target, &text)?;
    Ok(format!("namespace {ns}\n\n{}", include_str!("sleep_inhibitor.blood")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_sleep_inhibitor_targets_and_rejects_drift() {
        for cfg in [
            "unix\ntarget_os=\"macos\"\ntarget_arch=\"aarch64\"\ntarget_pointer_width=\"64\"",
            "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
            "windows\ntarget_os=\"windows\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
            "unix\ntarget_os=\"freebsd\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
        ] {
            let target = Target::parse(cfg).unwrap();
            check(&target, LIB).unwrap();
        }
        let macos = Target::parse(
            "unix\ntarget_os=\"macos\"\ntarget_arch=\"aarch64\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        assert!(check(&macos, &LIB.replace("if !self.enabled", "if self.enabled")).is_err());
    }
}
