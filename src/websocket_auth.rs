//! Lower the upgrade policy, not the HTTP server or the clap argument parser.
use super::{context_ids::parse, links, string};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};
use syn::{Expr, Item, Lit};

pub const PACKAGE: &str = "codex-websocket-auth";
const CONTRACT: &str = include_str!("websocket_auth.rs.in");

fn paths<'a>(
    entries: &[Value],
    libs: &'a BTreeMap<String, links::Library>,
) -> Result<&'a str, String> {
    let mut required: BTreeMap<&str, (&str, &[&str])> = BTreeMap::from([
        ("anyhow", ("^1", &[][..])),
        ("clap", ("^4", &["derive"][..])),
        ("constant_time_eq", ("^0.3.1", &[][..])),
        ("http", ("^1.3.1", &[][..])),
        ("jsonwebtoken", ("^9.3.1", &[][..])),
        ("serde", ("^1", &["rc", "derive"][..])),
        ("sha2", ("^0.10", &[][..])),
        ("time", ("^0.3.47", &[][..])),
    ]);
    let mut paths = None;
    for d in entries.iter().filter(|d| d["kind"] != "dev") {
        let name = string(d, "name")?;
        if !d["kind"].is_null()
            || !d["rename"].is_null()
            || !d["target"].is_null()
            || d["optional"] != false
            || d["uses_default_features"] != true
        {
            return Err(format!(
                "unsupported websocket-auth dependency configuration: {name}"
            ));
        }
        if name == "codex-utils-absolute-path"
            && paths.is_none()
            && d["source"].is_null()
            && d["features"] == serde_json::json!([])
        {
            let lib = libs
                .get(string(d, "path")?)
                .filter(|l| {
                    l.name == "codex_utils_absolute_path"
                        && l.backend == links::Backend::AbsolutePaths
                })
                .ok_or("missing absolute path binding")?;
            paths = Some(lib.namespace.as_str());
        } else if !required.remove(name).is_some_and(|(req, features)| {
            d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                && d["path"].is_null()
                && d["req"] == req
                && d["features"] == serde_json::json!(features)
        }) {
            return Err(format!("unsupported websocket-auth dependency: {name}"));
        }
    }
    if !required.is_empty() {
        return Err("missing websocket-auth dependency".into());
    }
    paths.ok_or_else(|| "missing absolute path dependency".into())
}

// Only the two numeric policy inputs vary. Compare the remaining production AST,
// including all verification branches, before substituting into the Blood backend.
fn model(source: &str, target: &Target) -> Result<(String, u64, u64), String> {
    let mut file = parse(source)?;
    target.resolve(&mut file)?;
    let mut number = |name: &str| -> Result<u64, String> {
        for item in &mut file.items {
            if let Item::Const(c) = item
                && c.ident == name
                && let Expr::Lit(expr) = c.expr.as_mut()
                && let Lit::Int(n) = &expr.lit
                && n.suffix().is_empty()
            {
                let value = n.base10_parse::<u64>().map_err(|e| e.to_string())?;
                expr.lit = syn::parse_quote!(0);
                return Ok(value);
            }
        }
        Err(format!("missing integer literal: {name}"))
    };
    let skew = number("DEFAULT_MAX_CLOCK_SKEW_SECONDS")?;
    let minimum = number("MIN_SIGNED_BEARER_SECRET_BYTES")?;
    Ok((file.into_token_stream().to_string(), skew, minimum))
}

fn emit(source: &str, ns: &str, target: &Target, paths: &str) -> Result<String, String> {
    let (shape, skew, minimum) = model(source, target)?;
    if shape != model(CONTRACT, target)?.0 {
        return Err("unsupported websocket-auth policy".into());
    }
    let body = include_str!("websocket_auth.blood")
        .replace("@paths@", paths)
        .replace("@skew@", &skew.to_string())
        .replace("@minimum@", &minimum.to_string());
    Ok(format!("namespace {ns}\n\n{body}"))
}

pub fn translate(
    source: &Path,
    ns: &str,
    target: &Target,
    entries: &[Value],
    libs: &BTreeMap<String, links::Library>,
) -> Result<String, String> {
    if !target.dependency("cfg(any(target_os=\"linux\",target_os=\"macos\"))", "")? {
        return Err("websocket-auth requires POSIX path bindings".into());
    }
    emit(
        &fs::read_to_string(source).map_err(|e| e.to_string())?,
        ns,
        target,
        paths(entries, libs)?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrade_policy_lowers_literals_but_rejects_verification_drift() {
        let t = Target::parse(
            "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        let input = CONTRACT
            .replace("u64 = 30;", "u64 = 5;")
            .replace("usize = 32;", "usize = 64;");
        let code = emit(&input, "fixture", &t, "fixture_paths").unwrap();
        assert!(code.contains("ws_max_clock_skew_seconds ?? 5"));
        assert!(code.contains("value.len() < 64"));
        assert!(code.contains("fixture_paths.AbsolutePathBuf.try_from"));
        assert!(emit(&CONTRACT.replace("now >", "now >="), "fixture", &t, "paths").is_err());
        assert!(emit(&CONTRACT.replace("HS256", "HS512"), "fixture", &t, "paths").is_err());
        assert!(emit("pub fn authorize_upgrade() {}", "fixture", &t, "paths").is_err());
    }
}
