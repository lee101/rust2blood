//! Lower direct-call timing against the dependency that owns path handles.
use quote::ToTokens;
use std::{collections::BTreeMap, path::Path};
use syn::{Expr, Item, Stmt, visit_mut::VisitMut};

type Types = BTreeMap<String, String>;
type Result<T> = std::result::Result<T, String>;
const MODEL: &str = include_str!("tool_timing.rs.in");
struct Strip;
impl VisitMut for Strip {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}
fn model(src: &str, types: &Types) -> Result<syn::File> {
    crate::modules::join(
        syn::parse_file(src).map_err(|e| e.to_string())?,
        Path::new("src/lib.rs"),
        Path::new("."),
        &Default::default(),
        "2024",
        types,
    )
}
fn phase(e: &Expr) -> Result<String> {
    match e {
        Expr::If(i) if i.attrs.is_empty() => {
            let condition = match i.cond.to_token_stream().to_string().as_str() {
                "self . active_user_waits > 0" => "waits > 0",
                "! self . active_auto_reviews . is_empty ()" => "has_reviews",
                _ => return Err("unknown blocking condition".into()),
            };
            let [Stmt::Expr(then, None)] = i.then_branch.stmts.as_slice() else {
                return Err("expected blocking branch".into());
            };
            let (_, other) = i.else_branch.as_ref().ok_or("missing tool fallback")?;
            Ok(format!(
                "if {condition} {{ {} }} else {{ {} }}",
                phase(then)?,
                phase(other)?
            ))
        }
        Expr::Block(b) if b.attrs.is_empty() && b.label.is_none() => {
            let [Stmt::Expr(v, None)] = b.block.stmts.as_slice() else {
                return Err("invalid timing branch".into());
            };
            phase(v)
        }
        _ => match e.to_token_stream().to_string().as_str() {
            "WorkKind :: UserWait" => Ok(".UserWait".into()),
            "WorkKind :: AutoReview" => Ok(".AutoReview".into()),
            "WorkKind :: Tools" => Ok(".Tools".into()),
            _ => Err("unsupported direct work category".into()),
        },
    }
}
fn inspect(mut file: syn::File) -> Result<(String, String)> {
    Strip.visit_file_mut(&mut file);
    let mut selector = None;
    for item in &mut file.items {
        if let Item::Impl(i) = item
            && i.self_ty.to_token_stream().to_string() == "DirectToolInvocation"
        {
            for entry in &mut i.items {
                if let syn::ImplItem::Fn(f) = entry
                    && f.sig.ident == "path_at"
                {
                    let Some(Stmt::Local(local)) = f.block.stmts.first_mut() else {
                        return Err("missing blocking selection".into());
                    };
                    let init = local.init.as_mut().ok_or("missing blocking expression")?;
                    let expr = phase(&init.expr)?;
                    if selector.replace(expr).is_some() {
                        return Err("duplicate path_at".into());
                    }
                    *init.expr = syn::parse_quote!(__phase);
                }
            }
        }
    }
    Ok((
        file.into_token_stream().to_string(),
        selector.ok_or("missing path_at")?,
    ))
}
pub fn translate(file: syn::File, ns: &str, types: &Types) -> Result<String> {
    let dep = types
        .get("codex_utils_critical_path::CriticalPath")
        .and_then(|v| v.strip_suffix(".CriticalPath"))
        .ok_or("missing path type")?;
    for name in ["ReviewExecution", "WorkKind"] {
        if types.get(&format!("codex_utils_critical_path::{name}"))
            != Some(&format!("{dep}.{name}"))
        {
            return Err("inconsistent path type provider".into());
        }
    }
    let (shape, selector) = inspect(file)?;
    if shape != inspect(model(MODEL, types)?)?.0 {
        return Err("unsupported tool timing or admission semantics".into());
    }
    let code = include_str!("tool_timing.blood")
        .replace("@PATH@", dep)
        .replace("@PHASE@", &selector);
    Ok(format!("namespace {ns}\n\n{code}"))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn types() -> Types {
        ["ReviewExecution", "WorkKind", "CriticalPath"]
            .into_iter()
            .map(|s| {
                (
                    format!("codex_utils_critical_path::{s}"),
                    format!("linked.paths.{s}"),
                )
            })
            .collect()
    }
    #[test]
    fn resolves_nested_types_and_reexports() {
        let types = types();
        let output = translate(model(MODEL, &types).unwrap(), "demo", &types).unwrap();
        assert!(output.contains("linked.paths.CriticalPath"));
        assert!(output.contains("if waits > 0 { .UserWait }"));
        assert!(!output.contains("@PATH@"));
        for (a, b) in [
            ("active_user_waits > 0", "active_user_waits > 1"),
            ("previous.ended_at <", "previous.ended_at <="),
            ("review.seal();", ""),
            ("owner_turn != turn_id", "owner_turn == turn_id"),
        ] {
            let changed = MODEL.replace(a, b);
            assert_ne!(changed, MODEL);
            assert!(translate(model(&changed, &types).unwrap(), "demo", &types).is_err());
        }
        let mut missing = types.clone();
        missing.remove("codex_utils_critical_path::ReviewExecution");
        assert!(model(MODEL, &missing).is_err());
        assert!(model(&MODEL.replace("::ReviewExecution;", "::Private;"), &types).is_err());
    }
}
