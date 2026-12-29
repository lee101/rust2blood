//! Bind tool-output budgets to the already translated string package.
use super::{
    context_ids::{inline_protocol, parse},
    inside, links, string,
};
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};
use syn::{File, ImplItem, Item};

pub const PACKAGE: &str = "codex-utils-output-truncation";
const SOURCE: &str = include_str!("output.rs.in");
const PROTOCOL: &str = include_str!("output_protocol.rs.in");

fn tokens(v: &impl ToTokens) -> String {
    v.to_token_stream().to_string()
}

fn protocol(policy: &File, mcp: &File, models: &File) -> Result<(), String> {
    for decl in parse(PROTOCOL)?.items {
        let source = match &decl {
            Item::Enum(e) if e.ident == "TruncationPolicy" => policy,
            Item::Impl(i) if tokens(&i.self_ty) == "TruncationPolicy" => policy,
            Item::Struct(s) if s.ident == "CallToolResult" => mcp,
            Item::Fn(_) => mcp,
            Item::Impl(i) => {
                let method = tokens(&i.items[0]);
                let checked = models.items.iter().any(|item| {
                    let Item::Impl(actual) = item else {
                        return false;
                    };
                    actual.trait_.is_none()
                        && actual.attrs.is_empty()
                        && tokens(&actual.self_ty) == "CallToolResult"
                        && actual.items.iter().any(|m| {
                            matches!(m, ImplItem::Fn(f) if f.sig.ident == "without_auth_challenge" && tokens(f) == method)
                        })
                });
                if !checked {
                    return Err("unsupported auth challenge redaction".into());
                }
                continue;
            }
            _ => models,
        };
        let key = |item: &Item| match item {
            Item::Struct(s) => Some(s.ident.to_string()),
            Item::Enum(e) => Some(e.ident.to_string()),
            Item::Fn(f) => Some(f.sig.ident.to_string()),
            Item::Impl(i) => Some(tokens(&i.self_ty)),
            _ => None,
        };
        let name = key(&decl).ok_or("unknown truncation binding")?;
        let expected = tokens(&decl);
        if !source
            .items
            .iter()
            .any(|item| key(item).as_ref() == Some(&name) && tokens(item) == expected)
        {
            return Err(format!("unsupported truncation protocol: {name}"));
        }
    }
    Ok(())
}

fn lower(source: &str, ns: &str, text: &str) -> Result<String, String> {
    let mut file = parse(source)?;
    let mut limits = Vec::new();
    for item in &mut file.items {
        if let Item::Impl(i) = item
            && tokens(&i.self_ty) == "ErrorContextBudget"
        {
            for m in &mut i.items {
                if let ImplItem::Const(c) = m
                    && let syn::Expr::Lit(l) = &mut c.expr
                    && let syn::Lit::Int(n) = &mut l.lit
                {
                    limits.push(n.base10_parse::<u64>().map_err(|e| e.to_string())?);
                    *n = match c.ident.to_string().as_str() {
                        "MAX_DETAIL_BYTES" => syn::parse_quote!(256),
                        "MAX_TOTAL_BYTES" => syn::parse_quote!(512),
                        _ => return Err("unexpected error context limit".into()),
                    };
                }
            }
        }
    }
    if limits.len() != 2 || tokens(&file) != tokens(&parse(SOURCE)?) {
        return Err("unsupported output truncation rules".into());
    }
    let body = include_str!("output.blood")
        .replace("codex_utils_string.", &format!("{text}."))
        .replace("@DETAIL@", &limits[0].to_string())
        .replace("@TOTAL@", &limits[1].to_string());
    Ok(format!("namespace {ns}\n\n{body}"))
}

pub(super) fn bindings<'a>(
    pkg: &Value,
    deps: &[Value],
    libs: &'a BTreeMap<String, links::Library>,
) -> Result<(std::path::PathBuf, &'a str), String> {
    if deps.len() != 3
        || deps.iter().any(|d| {
            !d["kind"].is_null()
                || !d["rename"].is_null()
                || d["optional"] != false
                || d["uses_default_features"] != true
        })
    {
        return Err("unsupported protocol/string dependencies".into());
    }
    let dep = deps
        .iter()
        .find(|d| inline_protocol(pkg, d))
        .ok_or("missing protocol binding")?;
    let text = deps
        .iter()
        .find(|d| {
            d["name"] == "codex-utils-string"
                && d["source"].is_null()
                && d["features"] == serde_json::json!([])
        })
        .and_then(|d| libs.get(d["path"].as_str()?))
        .filter(|lib| lib.name == "codex_utils_string")
        .ok_or("missing string binding")?;
    if !deps.iter().any(|d| {
        d["name"] == "serde_json"
            && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
            && d["req"]
                .as_str()
                .is_some_and(|r| r == "^1" || r.starts_with("^1."))
            && d["features"] == serde_json::json!([])
    }) {
        return Err("unsupported JSON binding".into());
    }
    let dir = Path::new(string(dep, "path")?).join("src");
    Ok((dir, &text.namespace))
}

pub fn translate(
    root: &Path,
    pkg: &Value,
    src: &Path,
    ns: &str,
    deps: &[Value],
    libs: &BTreeMap<String, links::Library>,
) -> Result<String, String> {
    let (dir, text) = bindings(pkg, deps, libs)?;
    let read = |name: &str| {
        let file = inside(
            root,
            dir.join(name).to_str().ok_or("non-UTF8 protocol path")?,
        )?;
        parse(&fs::read_to_string(file).map_err(|e| e.to_string())?)
    };
    protocol(&read("protocol.rs")?, &read("mcp.rs")?, &read("models.rs")?)?;
    lower(
        &fs::read_to_string(src).map_err(|e| e.to_string())?,
        ns,
        text,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_flow_but_changed_accounting_is_rejected() {
        let code = lower(&SOURCE.replace("512", "731"), "p", "s").unwrap();
        assert!(code.contains("731") && code.contains("s.plan_token_truncation"));
        for (old, new) in [
            ("1.2", "1.1"),
            ("cost <= remaining_budget", "cost < remaining_budget"),
            ("without_auth_challenge", "clone"),
            ("bytes < link_budget", "bytes <= link_budget"),
            ("max_bytes / 2", "max_bytes / 3"),
            ("previous.max", "previous.min"),
        ] {
            assert!(lower(&SOURCE.replace(old, new), "p", "s").is_err());
        }
    }
    #[test]
    fn checks_redaction_plain_text_and_policy() {
        let good = parse(PROTOCOL).unwrap();
        protocol(&good, &good, &good).unwrap();
        for (old, new) in [
            ("mcp/www_authenticate", "other"),
            ("fields.len() != 2", "fields.len() < 2"),
            ("ceil", "floor"),
        ] {
            let changed = parse(&PROTOCOL.replace(old, new)).unwrap();
            assert!(protocol(&changed, &changed, &changed).is_err());
        }
    }
}
