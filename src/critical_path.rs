//! Compile enum-indexed accounting and the depth bound. Bind the persistent
//! Arc graph and its synchronization to one Blood timeline per observed turn.
use quote::ToTokens;
use std::path::Path;
use syn::{Expr, Item, Pat, Stmt, visit_mut::VisitMut};

const SHAPE: &str = include_str!("critical_path.rs.in");
type Result<T> = std::result::Result<T, String>;
struct WithoutDocs;
impl VisitMut for WithoutDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}

fn model(source: &str) -> Result<syn::File> {
    let file = syn::parse_file(source).map_err(|e| e.to_string())?;
    crate::modules::join(
        file,
        Path::new("src/lib.rs"),
        Path::new("."),
        &Default::default(),
        "2024",
        &Default::default(),
    )
}

fn prepare(mut file: syn::File) -> Result<(String, String)> {
    WithoutDocs.visit_file_mut(&mut file);
    let mut code = String::new();
    for item in &mut file.items {
        match item {
            Item::Const(c) if c.ident == "MAX_PATH_DEPTH" => {
                let Expr::Lit(lit) = c.expr.as_mut() else {
                    return Err("expected literal depth".into());
                };
                let syn::Lit::Int(n) = &lit.lit else {
                    return Err("expected integer depth".into());
                };
                let depth = n.base10_parse::<u64>().map_err(|e| e.to_string())?;
                if depth == 0 || !matches!(n.suffix(), "" | "usize") {
                    return Err("invalid critical path depth".into());
                }
                code.push_str(&format!("pub fn max_path_depth() -> u64 {{ {depth} }}\n"));
                lit.lit = syn::parse_quote!(1);
            }
            Item::Enum(e) if e.ident == "WorkKind" => {
                let names = e
                    .variants
                    .iter()
                    .map(|v| v.ident.to_string())
                    .collect::<Vec<_>>();
                code.push_str(&format!(
                    "@derive(Copy, std.Eq)\npub enum WorkKind {{ {} }}\n",
                    names.join(", ")
                ));
            }
            Item::Impl(i) if i.self_ty.to_token_stream().to_string() == "PathDurations" => {
                for m in &i.items {
                    let syn::ImplItem::Fn(f) = m else { continue };
                    if f.sig.ident != "record" {
                        continue;
                    }
                    let Some(Stmt::Local(local)) = f.block.stmts.get(1) else {
                        return Err("missing duration target".into());
                    };
                    let Some(Expr::Match(selection)) = local.init.as_ref().map(|v| v.expr.as_ref())
                    else {
                        return Err("expected duration match".into());
                    };
                    code.push_str("priv fn record(mut totals: PathDurations, kind: WorkKind, duration: u64) {\n    if kind is .Unknown { totals.auto_review_overhead = .None; totals.sampling_engine = .None }\n    match kind {\n");
                    for arm in &selection.arms {
                        let Pat::Path(p) = &arm.pat else {
                            return Err("expected category".into());
                        };
                        let Expr::Reference(r) = arm.body.as_ref() else {
                            return Err("expected reference".into());
                        };
                        let Expr::Field(field) = r.expr.as_ref() else {
                            return Err("expected duration field".into());
                        };
                        let name = &p.path.segments.last().ok_or("missing category")?.ident;
                        let field = field.member.to_token_stream();
                        code.push_str(&format!(
                            "        .{name} => {{ totals.{field} += duration }}\n"
                        ));
                    }
                    code.push_str("    }\n}\n");
                }
            }
            _ => {}
        }
    }
    Ok((file.into_token_stream().to_string(), code))
}

pub fn translate(file: syn::File, namespace: &str) -> Result<String> {
    let (shape, code) = prepare(file)?;
    if shape != prepare(model(SHAPE)?)?.0 {
        return Err("unsupported critical path or observation semantics".into());
    }
    Ok(format!(
        "namespace {namespace}\n\n{code}\n{}",
        include_str!("critical_path.blood")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compile_depth_and_reject_observer_drift() {
        let file = model(&SHAPE.replace("16_384", "37")).unwrap();
        let code = translate(file, "probe").unwrap();
        assert!(code.contains("-> u64 { 37 }"));
        assert!(code.contains(".Tools => { totals.tools += duration }"));
        for (from, to) in [
            ("16_384", "0"),
            ("depth > MAX_PATH_DEPTH", "depth >= MAX_PATH_DEPTH"),
            ("state.unknown |= !known", "state.unknown |= known"),
            ("other.end() > self.end()", "other.end() >= self.end()"),
            ("timing.ttft.checked_add", "timing.ttft.checked_sub"),
            ("&mut self.tools", "&mut self.sampling"),
        ] {
            let changed = SHAPE.replace(from, to);
            assert_ne!(changed, SHAPE);
            assert!(
                translate(model(&changed).unwrap(), "probe").is_err(),
                "{from}"
            );
        }
    }
}
