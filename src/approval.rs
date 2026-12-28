//! Specialize the protocol constructors reached with empty writable roots.
//! No filesystem resolution or sandbox enforcement happens in this binding.
use super::{
    context_ids::{inline_protocol, parse},
    inside, string,
};
use quote::ToTokens;
use serde_json::Value;
use std::{fs, path::Path};
use syn::{Expr, File, ImplItem, Item, Stmt, Token, parse::Parser, punctuated::Punctuated};

pub const PACKAGE: &str = "codex-utils-approval-presets";
const SOURCE: &str = include_str!("approval.rs.in");
const PROTOCOL: &str = include_str!("approval_protocol.rs.in");

fn tokens(v: &impl ToTokens) -> String {
    v.to_token_stream().to_string()
}

fn protocol(models: &File, permissions: &File, policy: &File) -> Result<(), String> {
    for expected in parse(PROTOCOL)?.items {
        let source = match &expected {
            Item::Enum(e) if e.ident == "AskForApproval" => policy,
            Item::Enum(e) if e.ident != "PermissionProfile" => permissions,
            Item::Impl(i) if tokens(&i.self_ty).starts_with("FileSystem") => permissions,
            Item::Fn(_) => permissions,
            _ => models,
        };
        if let Item::Impl(i) = &expected {
            let ty = tokens(&i.self_ty);
            for method in &i.items {
                let ImplItem::Fn(f) = method else {
                    return Err("unexpected protocol binding".into());
                };
                let signature = tokens(method);
                let found = source.items.iter().any(|item| {
                    let Item::Impl(actual) = item else { return false };
                    actual.trait_.is_none() && actual.attrs.is_empty()
                        && actual.generics.params.is_empty() && actual.generics.where_clause.is_none()
                        && tokens(&actual.self_ty) == ty
                        && actual.items.iter().any(|m|matches!(m, ImplItem::Fn(g) if g.sig.ident == f.sig.ident && tokens(g) == signature))
                });
                if !found {
                    return Err(format!(
                        "unsupported permission constructor {ty}::{}",
                        f.sig.ident
                    ));
                }
            }
        } else {
            let name = |item: &Item| match item {
                Item::Const(c) => Some(c.ident.clone()),
                Item::Enum(e) => Some(e.ident.clone()),
                Item::Struct(s) => Some(s.ident.clone()),
                Item::Fn(f) => Some(f.sig.ident.clone()),
                _ => None,
            };
            let key = name(&expected).ok_or("unknown permission declaration")?;
            if !source
                .items
                .iter()
                .any(|item| name(item).as_ref() == Some(&key) && tokens(item) == tokens(&expected))
            {
                return Err(format!("unsupported permission declaration: {key}"));
            }
        }
    }
    Ok(())
}

// Capture UI strings, but require the exact policy, ordering and lookup guards.
fn normalize(file: &mut File) -> Result<Vec<String>, String> {
    let mut values = Vec::new();
    for item in &mut file.items {
        let Item::Fn(f) = item else { continue };
        if f.sig.ident != "builtin_approval_presets" {
            continue;
        }
        let [Stmt::Expr(Expr::Macro(expr), None)] = f.block.stmts.as_mut_slice() else {
            return Err("expected preset vector".into());
        };
        let mut rows = Punctuated::<Expr, Token![,]>::parse_terminated
            .parse2(expr.mac.tokens.clone())
            .map_err(|e| e.to_string())?;
        for row in &mut rows {
            let Expr::Struct(p) = row else {
                return Err("expected preset record".into());
            };
            for field in &mut p.fields {
                if matches!(tokens(&field.member).as_str(), "label" | "description") {
                    let Expr::Lit(lit) = &field.expr else {
                        return Err("expected literal".into());
                    };
                    let syn::Lit::Str(text) = &lit.lit else {
                        return Err("expected text".into());
                    };
                    let s = text.value();
                    if s.chars().any(char::is_control) {
                        return Err("control character in preset".into());
                    }
                    values.push(format!("{:?}", s.replace('$', "$$")));
                    field.expr = syn::parse_quote!("");
                }
            }
        }
        expr.mac.tokens = rows.into_token_stream();
    }
    Ok(values)
}

fn lower(src: &str, ns: &str) -> Result<String, String> {
    let mut file = parse(src)?;
    let values = normalize(&mut file)?;
    let mut reference = parse(SOURCE)?;
    normalize(&mut reference)?;
    if values.len() != 6 || tokens(&file) != tokens(&reference) {
        return Err("unsupported approval preset or lookup".into());
    }
    let mut parts = include_str!("approval.blood").split("@TEXT@");
    let mut out = format!("namespace {ns}\n\n{}", parts.next().unwrap());
    for value in values {
        out.push_str(&value);
        out.push_str(parts.next().ok_or("missing preset template slot")?);
    }
    Ok(out)
}

pub fn translate(
    root: &Path,
    pkg: &Value,
    src: &Path,
    ns: &str,
    deps: &[Value],
) -> Result<String, String> {
    let [dep] = deps else {
        return Err("expected one protocol dependency".into());
    };
    if !inline_protocol(pkg, dep) {
        return Err("unsupported approval protocol dependency".into());
    }
    let dir = Path::new(string(dep, "path")?).join("src");
    let read = |name: &str| {
        let file = inside(
            root,
            dir.join(name).to_str().ok_or("non-UTF8 protocol path")?,
        )?;
        parse(&fs::read_to_string(file).map_err(|e| e.to_string())?)
    };
    protocol(
        &read("models.rs")?,
        &read("permissions.rs")?,
        &read("protocol.rs")?,
    )?;
    lower(&fs::read_to_string(src).map_err(|e| e.to_string())?, ns)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_grants_and_inheritance_but_translates_display_text() {
        let code = lower(&SOURCE.replace("Read Only", "Read $only"), "p").unwrap();
        assert!(code.contains("Read $$only"));
        for (old, new) in [
            ("OnRequest", "Never"),
            ("extends.is_some", "extends.is_none"),
            (
                "PermissionProfile::workspace_write()",
                "PermissionProfile::Disabled",
            ),
        ] {
            assert!(lower(&SOURCE.replace(old, new), "p").is_err());
        }
    }
    #[test]
    fn rejects_policy_drift() {
        let good = parse(PROTOCOL).unwrap();
        protocol(&good, &good, &good).unwrap();
        for (old, new) in [
            (".aws", ".other"),
            ("::Skip", "::Create"),
            ("::Restricted", "::Enabled"),
            ("left == right", "true"),
            ("kebab-case", "snake_case"),
        ] {
            let changed = parse(&PROTOCOL.replace(old, new)).unwrap();
            assert!(protocol(&changed, &changed, &changed).is_err());
        }
    }
}
