//! Explicit root boundary for compile-time UTF-8 includes.
use std::{fs, path::Path};
use syn::{Expr, Item, Type};
pub fn translate(root: &Path, source: &Path, namespace: &str) -> Result<String, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let checked = |path: &Path| {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        if !path.starts_with(&root) || !path.is_file() {
            return Err("resource outside package or non-file".to_string());
        }
        Ok(path)
    };
    let path = checked(source)?;
    let file = syn::parse_file(&fs::read_to_string(&path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if !file.attrs.is_empty() {
        return Err("file attributes".into());
    }
    let mut out = format!("namespace {namespace}\n");
    for item in file.items {
        let Item::Const(c) = item else {
            return Err("expected resource constants only".into());
        };
        if c.attrs.iter().any(|a| !a.path().is_ident("doc"))
            || !matches!(&*c.ty,Type::Reference(r) if r.mutability.is_none() && matches!(&*r.elem,Type::Path(p) if p.path.is_ident("str")))
        {
            return Err("expected unconditional string".into());
        }
        let Expr::Macro(m) = *c.expr else {
            return Err("expected include_str!".into());
        };
        if !m.mac.path.is_ident("include_str") {
            return Err("expected include_str!".into());
        }
        let rel = m
            .mac
            .parse_body::<syn::LitStr>()
            .map_err(|e| e.to_string())?
            .value();
        let text = fs::read_to_string(checked(&path.parent().ok_or("missing parent")?.join(rel))?)
            .map_err(|e| e.to_string())?;
        let name = c.ident.to_string().to_ascii_lowercase();
        let value = format!("{:?}", text.replace('$', "$$"));
        out.push_str(&format!("\npub fn {name}() -> str {{ {value} }}\n"));
    }
    if !out.contains("pub fn ") {
        return Err("no resources".into());
    }
    Ok(out)
}
