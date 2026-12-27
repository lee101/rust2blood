//! Generate owned data declarations. No serde or ABI compatibility is inferred.
use std::collections::{BTreeMap, BTreeSet};
use syn::ext::IdentExt;
use syn::{Attribute, Fields, GenericArgument, Item, PathArguments, Type};

fn conditional(attrs: &[Attribute]) -> bool {
    attrs
        .iter()
        .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
}
fn plain(n: &syn::Ident) -> String {
    n.unraw().to_string()
}
fn lower(t: &Type, known: &BTreeSet<String>) -> Option<String> {
    match t {
        Type::Tuple(t) if t.elems.len() != 1 => Some(format!(
            "({})",
            t.elems
                .iter()
                .map(|x| lower(x, known))
                .collect::<Option<Vec<_>>>()?
                .join(", ")
        )),
        Type::Array(a) => {
            let syn::Expr::Lit(len) = &a.len else {
                return None;
            };
            let syn::Lit::Int(n) = &len.lit else {
                return None;
            };
            let n = n.base10_parse::<u64>().ok()?;
            if !(1..=4096).contains(&n) {
                return None;
            }
            Some(format!("[{}; {n}]", lower(&a.elem, known)?))
        }
        Type::Path(p) if p.qself.is_none() && p.path.segments.len() == 1 => {
            let part = p.path.segments.first()?;
            let n = plain(&part.ident);
            match &part.arguments {
                PathArguments::None => match n.as_str() {
                    "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64" | "bool"
                    | "f32" | "f64" => Some(n),
                    "usize" => Some("u64".into()),
                    "isize" => Some("i64".into()),
                    "String" => Some("str".into()),
                    _ if known.contains(&n) => Some(format!("Rust{n}")),
                    _ => None,
                },
                PathArguments::AngleBracketed(a)
                    if matches!(n.as_str(), "Vec" | "Option" | "Box" | "Result") =>
                {
                    let count = if n == "Result" { 2 } else { 1 };
                    if a.args.len() != count {
                        return None;
                    }
                    let args = a
                        .args
                        .iter()
                        .map(|arg| {
                            if let GenericArgument::Type(t) = arg {
                                lower(t, known)
                            } else {
                                None
                            }
                        })
                        .collect::<Option<Vec<_>>>()?;
                    Some(format!("{n}<{}>", args.join(", ")))
                }
                _ => None,
            }
        }
        _ => None,
    }
}
fn fields(f: &Fields, known: &BTreeSet<String>, vis: &str) -> Option<String> {
    let mut parts = vec![];
    for (i, field) in f.iter().enumerate() {
        if conditional(&field.attrs) {
            return None;
        }
        let name = field
            .ident
            .as_ref()
            .map(plain)
            .unwrap_or_else(|| i.to_string());
        parts.push(format!("{vis}f_{name}: {}", lower(&field.ty, known)?));
    }
    Some(parts.join(", "))
}
fn declaration(item: &Item, known: &BTreeSet<String>) -> Option<String> {
    match item {
        Item::Struct(s) if s.generics.params.is_empty() && !conditional(&s.attrs) => Some(format!(
            "pub struct Rust{} {{ {} }}",
            plain(&s.ident),
            fields(&s.fields, known, "pub ")?
        )),
        Item::Enum(e)
            if e.generics.params.is_empty() && !conditional(&e.attrs) && !e.variants.is_empty() =>
        {
            let mut parts = vec![];
            for v in &e.variants {
                if conditional(&v.attrs) || v.discriminant.is_some() {
                    return None;
                }
                let mut value = format!("V{}", plain(&v.ident));
                if !v.fields.is_empty() {
                    value.push_str(&format!(" {{ {} }}", fields(&v.fields, known, "")?))
                }
                parts.push(value)
            }
            Some(format!(
                "pub enum Rust{} {{ {} }}",
                plain(&e.ident),
                parts.join(", ")
            ))
        }
        _ => None,
    }
}
pub fn shapes(items: &[Item], ns: &str, out: &mut String, skipped: &mut Vec<String>) -> usize {
    let mut waiting = BTreeMap::new();
    let mut duplicates = BTreeSet::new();
    let mut count = 0;
    for item in items {
        let id = match item {
            Item::Struct(s) => plain(&s.ident),
            Item::Enum(e) => plain(&e.ident),
            Item::Mod(m) if !conditional(&m.attrs) => {
                if let Some((_, items)) = &m.content {
                    count += shapes(items, &format!("{ns}.m_{}", plain(&m.ident)), out, skipped)
                }
                continue;
            }
            _ => continue,
        };
        if waiting.insert(id.clone(), item).is_some() {
            duplicates.insert(id);
        }
    }
    let mut known = BTreeSet::new();
    let mut defs = vec![];
    loop {
        let before = waiting.len();
        waiting.retain(|name, item| {
            if !duplicates.contains(name)
                && let Some(def) = declaration(item, &known)
            {
                known.insert(name.clone());
                defs.push(def);
                false
            } else {
                true
            }
        });
        if before == waiting.len() {
            break;
        }
    }
    skipped.extend(waiting.keys().map(|n| format!("{ns}.{n}")));
    if !defs.is_empty() {
        out.push_str(&format!("\nnamespace {ns}\n\n{}\n", defs.join("\n")));
    }
    count + defs.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_dependencies_and_rejects_unknown_layouts() {
        let file=syn::parse_file("struct A { field: Option<Vec<Z>> } enum Z { Empty, Text(String), N { n: usize } } struct Broken(Arc<A>); struct Generic<T>(T);").unwrap();
        let mut out = String::new();
        let mut rejected = vec![];
        assert_eq!(shapes(&file.items, "demo", &mut out, &mut rejected), 2);
        assert!(out.contains("f_field: Option<Vec<RustZ>>"));
        assert_eq!(rejected, ["demo.Broken", "demo.Generic"]);
    }
}
