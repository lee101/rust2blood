//! Cargo and Bazel fixture resolution. Build-context values belong to the
//! caller, not the machine translating the library.
use super::{context_ids::parse, inside};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{fs, path::Path};
use syn::{Expr, Item, Lit, Stmt};

pub const PACKAGE: &str = "codex-utils-cargo-bin";
const SOURCE: &str = include_str!("cargo_bin.rs.in");
const EXEC: &str = include_str!("cargo_bin_executable.rs.in");

fn dependencies(deps: &[Value]) -> bool {
    let registry = "registry+https://github.com/rust-lang/crates.io-index";
    let runfiles =
        "git+https://github.com/dzbarsky/rules_rust?rev=b56cbaa8465e74127f1ea216f813cd377295ad81";
    let required = [
        ("assert_cmd", registry, "^2"),
        ("thiserror", registry, "^2.0.17"),
        ("runfiles", runfiles, "*"),
    ];
    deps.len() == required.len()
        && required.iter().all(|&(name, source, req)| {
            deps.iter().any(|d| {
                d["name"] == name
                    && d["source"] == source
                    && d["req"] == req
                    && d["features"] == serde_json::json!([])
                    && d["uses_default_features"] == true
                    && d["optional"] == false
                    && d["target"].is_null()
                    && d["kind"].is_null()
                    && d["rename"].is_null()
            })
        })
}

fn model(text: &str) -> Result<(String, String, u32), String> {
    let mut file = parse(text)?;
    let mut marker = None;
    let mut depth = None;
    for item in &mut file.items {
        if let Item::Const(c) = item
            && c.ident == "RUNFILES_MANIFEST_ONLY_ENV"
            && let Expr::Lit(e) = c.expr.as_mut()
            && let Lit::Str(s) = &e.lit
        {
            let key = s.value();
            if key.is_empty()
                || !key
                    .bytes()
                    .all(|b| b == b'_' || b.is_ascii_uppercase() || b.is_ascii_digit())
            {
                return Err("invalid runfiles environment key".into());
            }
            marker = Some(key);
            e.lit = syn::parse_quote!("ENV");
        }
        if let Item::Fn(f) = item
            && f.sig.ident == "repo_root"
        {
            for stmt in &mut f.block.stmts {
                if let Stmt::Expr(Expr::ForLoop(l), _) = stmt
                    && let Expr::Range(range) = &mut *l.expr
                    && let Some(Expr::Lit(e)) = range.end.as_deref_mut()
                    && let Lit::Int(n) = &e.lit
                    && n.suffix().is_empty()
                {
                    depth = Some(n.base10_parse::<u32>().map_err(|e| e.to_string())?);
                    e.lit = syn::parse_quote!(0);
                }
            }
        }
    }
    Ok((
        file.into_token_stream().to_string(),
        marker.ok_or("missing runfiles marker")?,
        depth.ok_or("missing repo root depth")?,
    ))
}

fn emit(source: &str, exec: &str, ns: &str) -> Result<String, String> {
    let (shape, key, depth) = model(source)?;
    if shape != model(SOURCE)?.0
        || parse(exec)?.into_token_stream().to_string()
            != parse(EXEC)?.into_token_stream().to_string()
    {
        return Err("unsupported test binary lookup, runfiles or fixture operations".into());
    }
    let body = include_str!("cargo_bin.blood")
        .replace("@MARKER@", &key)
        .replace("@DEPTH@", &depth.to_string());
    Ok(format!("namespace {ns}\n\n{body}"))
}

pub fn translate(src: &Path, target: &Target, ns: &str, deps: &[Value]) -> Result<String, String> {
    if !dependencies(deps)
        || !target.dependency(
            "cfg(all(unix,not(windows),any(target_os=\"linux\",target_os=\"macos\")))",
            "",
        )?
    {
        return Err("unsupported cargo-bin dependencies or target".into());
    }
    let dir = src.parent().ok_or("missing cargo-bin source directory")?;
    if dir.join("executable/mod.rs").exists() {
        return Err("ambiguous executable fixture module".into());
    }
    let path = inside(
        dir,
        dir.join("executable.rs")
            .to_str()
            .ok_or("non-UTF8 source path")?,
    )?;
    let read = |s: &Path| fs::read_to_string(s).map_err(|e| e.to_string());
    emit(&read(src)?, &read(&path)?, ns)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_caller_context_and_fixture_policy() {
        let code = emit(
            &SOURCE
                .replace("0..4", "0..5")
                .replace("\"RUNFILES_MANIFEST_ONLY\"", "\"OTHER_MARKER\""),
            EXEC,
            "demo",
        )
        .unwrap();
        assert!(code.contains("0..5") && code.contains("\"OTHER_MARKER\""));
        for (a, b) in [
            ("raw.is_absolute()", "true"),
            ("_main", "other"),
            ("option_env!(\"BAZEL_PACKAGE\")", "None"),
            ("name.replace('-', \"_\")", "name.clone()"),
        ] {
            assert!(emit(&SOURCE.replace(a, b), EXEC, "demo").is_err(), "{a}");
        }
        for (a, b) in [("0o755", "0o777"), ("/bin/cp", "cp"), (".arg(\"--\")", "")] {
            assert!(emit(SOURCE, &EXEC.replace(a, b), "demo").is_err(), "{a}");
        }
    }
}
