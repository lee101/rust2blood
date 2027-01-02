//! Checks shared by source-mapped library and binary targets.
use super::{array, context_ids::parse, inside, string};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeSet, fs, path::Path};
use syn::Item;

pub(super) fn read(root: &Path, relative: &str) -> Result<String, String> {
    let path = root.join(relative);
    let path = inside(root, path.to_str().ok_or("invalid source path")?)?;
    fs::read_to_string(path).map_err(|e| format!("{relative}: {e}"))
}

pub(super) fn check(root: &Path, target: &Target, files: &[(&str, &str)]) -> Result<(), String> {
    for &(file, model) in files {
        super::provider_services::check(target, &read(root, file)?, model)
            .map_err(|e| format!("{file}: {e}"))?;
    }
    Ok(())
}

// Cargo has already removed dev-dependencies and inactive target edges.
// Validate the *exact* active dependency set, including feature flags, before
// permitting external runtimes to be replaced by portable Blood services.
pub(super) fn dependencies(
    entries: &[Value],
    expected: &[(&str, bool, &[&str])],
) -> Result<(), String> {
    check_dependencies(entries, expected, false)
}

pub(super) fn pinned_dependencies(
    entries: &[Value],
    expected: &[(&str, bool, &[&str])],
) -> Result<(), String> {
    check_dependencies(entries, expected, true)
}

fn check_dependencies(
    entries: &[Value],
    expected: &[(&str, bool, &[&str])],
    allow_build_and_active_target: bool,
) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for dep in entries {
        let name = string(dep, "name")?;
        let Some(&(_, defaults, features)) = expected.iter().find(|e| e.0 == name) else {
            return Err(format!("unexpected dependency {name}"));
        };
        let local = name.starts_with("codex-");
        let kind_ok = if allow_build_and_active_target {
            dep["kind"].is_null() || dep["kind"] == "build"
        } else {
            dep["kind"].is_null()
        };
        let target_ok = allow_build_and_active_target || dep["target"].is_null();
        let flags = array(dep, "features")?
            .iter()
            .map(|v| v.as_str().ok_or("invalid feature name"))
            .collect::<Result<BTreeSet<_>, _>>()?;
        if !seen.insert(name)
            || !kind_ok
            || !target_ok
            || !dep["rename"].is_null()
            || dep["optional"] != false
            || dep["uses_default_features"] != defaults
            || flags != features.iter().copied().collect()
            || local != dep["path"].is_string()
            || local != dep["source"].is_null()
        {
            return Err(format!("unsupported dependency contract: {name}"));
        }
    }
    for &(name, _, _) in expected {
        if !seen.contains(name) {
            return Err(format!("missing dependency: {name}"));
        }
    }
    Ok(())
}

// Validate selected items in a larger source file. Compare typed token trees,
// not unanchored strings which could match comments, tests, or unrelated code.
pub(super) fn items(source: &str, expected: &str) -> Result<(), String> {
    let file = parse(source)?;
    let tokens = |item: &Item| item.to_token_stream().to_string();
    let actual: Vec<_> = file.items.iter().map(tokens).collect();
    let model = parse(expected)?;
    if model.items.is_empty() {
        return Err("empty source contract".into());
    }
    for item in &model.items {
        let reference = tokens(item);
        if actual.iter().filter(|s| **s == reference).count() != 1 {
            return Err(format!("source contract changed: {:.72}", reference));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contracts_distinguish_declarations_comments_and_duplicates() {
        let item = "pub fn run() { dispatch() }";
        assert!(items(&format!("/// Documentation\n{item}"), item).is_ok());
        assert!(items(&format!("// {item}"), item).is_err());
        assert!(items(&format!("{item}\n{item}"), item).is_err());
        assert!(items("mod tests {pub fn run() { dispatch() }}", item).is_err());
        assert!(items(item, "").is_err());
    }
    #[test]
    fn dependency_features_ignore_order_but_not_additions() {
        let deps = &[("http", false, &["v1", "x"][..])];
        let dep = serde_json::json!({"name":"http","features":["x","v1"],"source":"registry",
            "optional":false,"uses_default_features":false});
        let valid = |d: &Value| dependencies(std::slice::from_ref(d), deps).is_ok();
        assert!(valid(&dep));
        assert!(dependencies(&[], deps).is_err());
        assert!(dependencies(&[dep.clone(), dep.clone()], deps).is_err());
        for (key, value) in [
            ("features", serde_json::json!(["v1", "x", "extra"])),
            ("rename", "other".into()),
            ("path", "local".into()),
            ("uses_default_features", true.into()),
            ("optional", true.into()),
            ("kind", "build".into()),
            ("target", "cfg(unix)".into()),
        ] {
            let mut changed = dep.clone();
            changed[key] = value;
            assert!(!valid(&changed), "{key}");
        }
    }
}
