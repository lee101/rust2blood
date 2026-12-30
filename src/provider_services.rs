//! Source-checked lowerings. The caller supplies filesystem and provider I/O
//! through Blood services, not through a linked Rust runtime.
use super::{context_ids::parse, inside, string};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub const OSS: &str = "codex-utils-oss";
const CONNECTORS: &str = "codex-connectors-extension";

fn deps(pkg: &Value) -> &'static [&'static str] {
    match pkg["name"].as_str() {
        Some(OSS) => &[
            "codex-http-client",
            "codex-lmstudio",
            "codex-model-provider-info",
            "codex-ollama",
        ],
        Some(CONNECTORS) => &[
            "codex-connectors",
            "codex-core-plugins",
            "codex-file-system",
            "codex-plugin",
            "codex-utils-path-uri",
            "serde_json",
            "thiserror",
            "tracing",
        ],
        _ => &[],
    }
}

pub fn supports(pkg: &Value) -> bool {
    !deps(pkg).is_empty()
}

pub fn bound(pkg: &Value, dep: &Value) -> bool {
    dep["name"]
        .as_str()
        .is_some_and(|name| deps(pkg).contains(&name))
        && dep["kind"].is_null()
        && dep["rename"].is_null()
        && dep["target"].is_null()
        && dep["optional"] == false
        && dep["uses_default_features"] == true
        && dep["features"].as_array().is_some_and(Vec::is_empty)
}

fn read(dir: &Path, name: &str) -> Result<String, String> {
    let path = inside(dir, dir.join(name).to_str().ok_or("invalid source path")?)?;
    fs::read_to_string(path).map_err(|e| e.to_string())
}

fn check(target: &Target, source: &str, expected: &str) -> Result<(), String> {
    let tokens = |s: &str| -> Result<String, String> {
        let mut file = parse(s)?;
        target.resolve(&mut file)?;
        Ok(file.into_token_stream().to_string())
    };
    if tokens(source)? != tokens(expected)? {
        return Err("provider service source contract changed".into());
    }
    Ok(())
}

fn verify_constant(source: &str, name: &str, value: &str) -> Result<(), String> {
    let reference: syn::Item = syn::parse_str(&format!("pub const {name}: &str = {value:?};"))
        .map_err(|e| e.to_string())?;
    if !parse(source)?
        .items
        .iter()
        .any(|item| item.to_token_stream().to_string() == reference.to_token_stream().to_string())
    {
        return Err(format!("unsupported provider constant {name}"));
    }
    Ok(())
}

pub fn translate(
    pkg: &Value,
    source: &Path,
    target: &Target,
    ns: &str,
    entries: &[Value],
) -> Result<String, String> {
    let mut paths = BTreeMap::new();
    for dep in entries.iter().filter(|d| d["kind"] != "dev") {
        let name = string(dep, "name")?;
        if !bound(pkg, dep) || paths.insert(name, dep).is_some() {
            return Err(format!("unsupported provider dependency {name}"));
        }
        if name.starts_with("codex-") && (!dep["source"].is_null() || !dep["path"].is_string()) {
            return Err(format!("expected a workspace dependency for {name}"));
        }
    }
    if paths.len() != deps(pkg).len() {
        return Err("missing provider dependencies".into());
    }
    let dependency = |name: &str, file: &str| read(Path::new(string(paths[name], "path")?), file);
    let root = fs::read_to_string(source).map_err(|e| e.to_string())?;
    let body = if pkg["name"] == OSS {
        check(target, &root, include_str!("oss.rs.in"))?;
        let ids = dependency("codex-model-provider-info", "src/lib.rs")?;
        verify_constant(&ids, "OLLAMA_OSS_PROVIDER_ID", "ollama")?;
        verify_constant(&ids, "LMSTUDIO_OSS_PROVIDER_ID", "lmstudio")?;
        for (name, model) in [
            ("codex-ollama", "gpt-oss:20b"),
            ("codex-lmstudio", "openai/gpt-oss-20b"),
        ] {
            verify_constant(&dependency(name, "src/lib.rs")?, "DEFAULT_OSS_MODEL", model)?;
        }
        include_str!("oss.blood").to_owned()
    } else {
        check(target, &root, include_str!("connectors.rs.in"))?;
        check(
            target,
            &read(
                source.parent().ok_or("missing module directory")?,
                "plugin_app.rs",
            )?,
            include_str!("plugin_app.rs.in"),
        )?;
        check(
            target,
            &dependency("codex-connectors", "src/plugin_config.rs")?,
            include_str!("plugin_config.rs.in"),
        )?;
        include_str!("connectors.blood")
            .replace("@TRIM@", include_str!("trim_view.blood").trim_end())
    };
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_service_logic_drift() {
        let target = Target::parse(
            "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        for (source, token) in [
            (include_str!("oss.rs.in"), "ensure_responses_supported"),
            (include_str!("plugin_app.rs.in"), "read_file_text"),
            (include_str!("plugin_config.rs.in"), "trim"),
        ] {
            check(&target, source, source).unwrap();
            assert!(check(&target, &source.replace(token, "changed"), source).is_err());
        }
    }

    #[test]
    fn rejects_provider_default_drift() {
        let text = r#"pub const DEFAULT_OSS_MODEL: &str = "gpt-oss:20b";"#;
        assert!(verify_constant(text, "DEFAULT_OSS_MODEL", "gpt-oss:20b").is_ok());
        assert!(verify_constant(text, "DEFAULT_OSS_MODEL", "other").is_err());
    }
}
