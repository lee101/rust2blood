//! Source-checked lowerings. The caller supplies filesystem and provider I/O
//! through Blood services, not through a linked Rust runtime.
use super::{context_ids::parse, inside, string};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub const OSS: &str = "codex-utils-oss";
pub const RESPONSE: &str = "codex-response-debug-context";
const CONNECTORS: &str = "codex-connectors-extension";
pub const COPY_FILE: &str = "codex-multi-env-copy-file";
pub const BOARD_HOST: &str = "codex-agent-message-board-host";
pub const ATTRIBUTION: &str = "codex-git-attribution";

fn deps(pkg: &Value) -> &'static [&'static str] {
    match pkg["name"].as_str() {
        Some(ATTRIBUTION) => &[
            "codex-backend-client",
            "codex-extension-api",
            "codex-features",
            "codex-http-client",
            "codex-login",
            "codex-model-provider",
            "codex-runtime-agent-instance",
            "serde_json",
            "tokio",
            "tokio-util",
        ],
        Some(BOARD_HOST) => &[
            "chrono",
            "codex-agent-message-board-client",
            "codex-agent-message-board-extension",
            "codex-core",
            "codex-extension-api",
            "codex-features",
            "codex-message-board",
            "codex-protocol",
            "codex-state",
            "codex-thread-store",
            "futures",
        ],
        Some(COPY_FILE) => &[
            "codex-extension-api",
            "codex-tools",
            "codex-utils-path-uri",
            "futures",
            "serde",
            "serde_json",
        ],
        Some(RESPONSE) => &[
            "base64",
            "codex-api",
            "codex-http-client",
            "http",
            "serde_json",
        ],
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
    let copy = pkg["name"] == COPY_FILE;
    let features: &[&str] = if copy && dep["name"] == "serde" {
        &["rc"]
    } else if pkg["name"] == ATTRIBUTION && dep["name"] == "tokio" {
        &["rt", "time"]
    } else if pkg["name"] == ATTRIBUTION && dep["name"] == "tokio-util" {
        &["rt"]
    } else {
        &[]
    };
    dep["name"]
        .as_str()
        .is_some_and(|name| deps(pkg).contains(&name))
        && dep["kind"].is_null()
        && dep["rename"].is_null()
        && dep["target"].is_null()
        && dep["optional"] == false
        && dep["uses_default_features"]
            == !((copy || pkg["name"] == BOARD_HOST) && dep["name"] == "futures")
        && dep["features"] == serde_json::json!(features)
}

fn read(dir: &Path, name: &str) -> Result<String, String> {
    let path = inside(dir, dir.join(name).to_str().ok_or("invalid source path")?)?;
    fs::read_to_string(path).map_err(|e| e.to_string())
}

pub(super) fn check(target: &Target, source: &str, expected: &str) -> Result<(), String> {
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

// The projected errors drop unobserved fields (notably raw response bodies).
// Require the complete upstream variants so additions cannot silently disappear.
fn check_error(source: &str, expected: &str) -> Result<(), String> {
    let contract = parse(expected)?;
    let [syn::Item::Enum(reference)] = contract.items.as_slice() else {
        return Err("expected a single error enum".into());
    };
    for item in parse(source)?.items {
        if let syn::Item::Enum(mut error) = item
            && error.ident == reference.ident
        {
            error.attrs.retain(|a| !a.path().is_ident("derive"));
            if error.into_token_stream().to_string() == reference.to_token_stream().to_string() {
                return Ok(());
            }
        }
    }
    Err(format!("unsupported {} projection", reference.ident))
}

fn check_method(source: &str, owner: &str, expected: &str) -> Result<(), String> {
    let reference: syn::ImplItemFn = syn::parse_str(expected).map_err(|e| e.to_string())?;
    for item in parse(source)?.items {
        if let syn::Item::Impl(block) = item
            && block.trait_.is_none()
            && block.self_ty.to_token_stream().to_string() == owner
        {
            for member in block.items {
                if let syn::ImplItem::Fn(mut method) = member
                    && method.sig.ident == reference.sig.ident
                {
                    method.attrs.retain(|a| !a.path().is_ident("doc"));
                    if method.to_token_stream().to_string()
                        == reference.to_token_stream().to_string()
                    {
                        return Ok(());
                    }
                }
            }
        }
    }
    Err(format!(
        "unsupported {owner}::{} contract",
        reference.sig.ident
    ))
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
    if pkg["name"] == RESPONSE {
        check(target, &root, include_str!("response_debug.rs.in"))?;
        check_error(
            &dependency("codex-api", "src/error.rs")?,
            include_str!("api_error.rs.in"),
        )?;
        check_error(
            &dependency("codex-http-client", "src/error.rs")?,
            include_str!("transport_error.rs.in"),
        )?;
        let headers = dependency("codex-http-client", "src/header_map.rs")?;
        let file = syn::parse_file(&headers).map_err(|e| e.to_string())?;
        let bindings = crate::request_ids::translate(&file, ns)?;
        if !bindings.contains("pub struct CodexHeaderMap ") {
            return Err("typed HTTP headers required for response diagnostics".into());
        }
        return Ok(format!(
            "{bindings}\n{}",
            concat!(
                include_str!("response_debug.blood"),
                "\n",
                include_str!("json_surrogates.blood")
            )
        ));
    }
    let body = if pkg["name"] == ATTRIBUTION {
        let dir = source.parent().ok_or("missing module directory")?;
        check(target, &root, include_str!("attribution_lib.rs.in"))?;
        check(
            target,
            &read(dir, "policy.rs")?,
            include_str!("attribution_policy.rs.in"),
        )?;
        let world = read(dir, "world_state.rs")?;
        check(
            target,
            &world,
            include_str!("attribution_world_state.rs.in"),
        )?;
        // Keep the prompt bytes, including newline boundaries, in one place.
        let mut body = String::new();
        for item in parse(&world)?.items {
            if let syn::Item::Const(c) = item {
                let syn::Expr::Lit(expr) = *c.expr else {
                    return Err("expected literal world state".into());
                };
                let syn::Lit::Str(value) = expr.lit else {
                    return Err("expected text world state".into());
                };
                body.push_str(&format!(
                    "pub const {}: str = {:?}\n",
                    c.ident,
                    value.value()
                ));
            }
        }
        body.push_str(include_str!("trim_view.blood"));
        body.push_str(include_str!("attribution.blood"));
        body
    } else if pkg["name"] == BOARD_HOST {
        check(target, &root, include_str!("board_host.rs.in"))?;
        check_method(
            &dependency("codex-message-board", "src/types.rs")?,
            "PostPreview",
            include_str!("board_notice.rs.in"),
        )?;
        let connection = dependency("codex-message-board", "src/local/connection.rs")?;
        for method in [
            include_str!("board_path.rs.in"),
            include_str!("board_same.rs.in"),
        ] {
            check_method(&connection, "LocalBoardConnection", method)?;
        }
        include_str!("board_host.blood").to_owned()
    } else if pkg["name"] == COPY_FILE {
        let dir = source.parent().ok_or("missing module directory")?;
        check(target, &root, include_str!("copy_file.rs.in"))?;
        check(
            target,
            &read(dir, "extension.rs")?,
            include_str!("copy_extension.rs.in"),
        )?;
        check(
            target,
            &read(dir, "tool.rs")?,
            include_str!("copy_tool.rs.in"),
        )?;
        include_str!("copy_file.blood").to_owned()
    } else if pkg["name"] == OSS {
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
            (include_str!("attribution_lib.rs.in"), "insert_if"),
            (
                include_str!("attribution_policy.rs.in"),
                "with_account_binding",
            ),
            (include_str!("attribution_world_state.rs.in"), "Unknown"),
            (include_str!("board_host.rs.in"), "1024"),
            (include_str!("copy_tool.rs.in"), "read_file_stream"),
            (include_str!("copy_extension.rs.in"), "tool_contributor"),
            (include_str!("response_debug.rs.in"), "auth_error_code"),
            (include_str!("oss.rs.in"), "ensure_responses_supported"),
            (include_str!("plugin_app.rs.in"), "read_file_text"),
            (include_str!("plugin_config.rs.in"), "trim"),
        ] {
            check(&target, source, source).unwrap();
            assert!(check(&target, &source.replace(token, "changed"), source).is_err());
        }
    }

    #[test]
    fn rejects_board_identity_drift() {
        let method = include_str!("board_same.rs.in");
        let source = format!("impl LocalBoardConnection {{ {method} }}");
        check_method(&source, "LocalBoardConnection", method).unwrap();
        assert!(check_method(&source.replace("==", "!="), "LocalBoardConnection", method).is_err());
    }

    #[test]
    fn rejects_debug_error_drift() {
        for expected in [
            include_str!("api_error.rs.in"),
            include_str!("transport_error.rs.in"),
        ] {
            check_error(expected, expected).unwrap();
            assert!(check_error(&expected.replace("StatusCode", "u16"), expected).is_err());
            assert!(check_error(&expected.replacen('{', "{ Unexpected,", 1), expected).is_err());
        }
    }

    #[test]
    fn rejects_provider_default_drift() {
        let text = r#"pub const DEFAULT_OSS_MODEL: &str = "gpt-oss:20b";"#;
        assert!(verify_constant(text, "DEFAULT_OSS_MODEL", "gpt-oss:20b").is_ok());
        assert!(verify_constant(text, "DEFAULT_OSS_MODEL", "other").is_err());
    }
}
