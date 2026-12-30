//! Bind the global instructions provider without requiring the whole extension API.
use super::{
    context_ids::{inline_protocol, parse},
    inside, links, string,
};
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub const PACKAGE: &str = "codex-home";
const CONTRACT: &str = include_str!("instructions.rs.in");

fn check(sources: [&str; 3]) -> Result<(), String> {
    for (source, expected) in sources.into_iter().zip(CONTRACT.split("// ---")) {
        if parse(source)?.into_token_stream().to_string()
            != parse(expected)?.into_token_stream().to_string()
        {
            return Err("unsupported global instruction policy or extension API".into());
        }
    }
    Ok(())
}

pub fn translate(
    root: &Path,
    pkg: &Value,
    source: &Path,
    ns: &str,
    entries: &[Value],
    libs: &BTreeMap<String, links::Library>,
) -> Result<String, String> {
    let mut paths = None;
    let mut api = None;
    let mut tokio = false;
    let mut tracing = false;
    for d in entries.iter().filter(|d| d["kind"] != "dev") {
        if !d["kind"].is_null()
            || !d["rename"].is_null()
            || !d["target"].is_null()
            || d["optional"] != false
            || d["uses_default_features"] != true
        {
            return Err("unsupported instruction dependency configuration".into());
        }
        let registry = d["source"] == "registry+https://github.com/rust-lang/crates.io-index";
        let features = &d["features"];
        match string(d, "name")? {
            "codex-extension-api" if inline_protocol(pkg, d) => {
                api = Some(Path::new(string(d, "path")?))
            }
            "codex-utils-absolute-path" if features == &serde_json::json!([]) => {
                paths = libs.get(string(d, "path")?).filter(|l| {
                    l.backend == links::Backend::AbsolutePaths
                        && l.name == "codex_utils_absolute_path"
                });
            }
            "tracing"
                if registry
                    && string(d, "req")?.starts_with("^0.1.")
                    && features == &serde_json::json!([]) =>
            {
                tracing = true
            }
            "tokio" if registry && d["req"] == "^1" && features == &serde_json::json!(["fs"]) => {
                tokio = true
            }
            _ => return Err("unsupported instruction dependency".into()),
        }
    }
    let (Some(paths), Some(api), true, true) = (paths, api, tokio, tracing) else {
        return Err("missing instruction dependencies".into());
    };
    let dir = source.parent().ok_or("missing instruction directory")?;
    if dir.join("instructions.rs").exists() || !api.starts_with(root) {
        return Err("ambiguous or external instructions module".into());
    }
    let read = |base: &Path, path: &Path| {
        fs::read_to_string(inside(base, path.to_str().ok_or("non-UTF8 path")?)?)
            .map_err(|e| e.to_string())
    };
    check([
        &read(dir, source)?,
        &read(dir, &dir.join("instructions/mod.rs"))?,
        &read(api, &api.join("src/user_instructions.rs"))?,
    ])?;
    Ok(format!(
        "namespace {ns}\n\n{}",
        include_str!("instructions.blood")
            .replace("@TRIM@", include_str!("trim_view.blood").trim_end())
            .replace("@paths@", &paths.namespace)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_changed_refresh_and_source_semantics() {
        let mut parts = CONTRACT.split("// ---");
        let files = [
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
        ];
        check(files).unwrap();
        for (i, from, to) in [
            (1, "warnings.is_empty()", "warnings.len() == 1"),
            (1, "AGENTS.override.md", "other"),
            (2, "Option<AbsolutePathBuf>", "String"),
        ] {
            let changed = files[i].replace(from, to);
            let mut altered = files;
            altered[i] = &changed;
            assert!(check(altered).is_err());
        }
    }
}
