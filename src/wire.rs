//! Standalone Serde records. Unknown representation changes reject a record.
use syn::{Attribute, Fields, GenericArgument, Item, PathArguments, Type, ext::IdentExt};

#[derive(Default)]
struct Attrs {
    serialize: bool,
    deserialize: bool,
    transparent: bool,
    deny: bool,
    default: bool,
    rename: Option<String>,
    alias: Option<String>,
    case: Option<String>,
}
fn attrs(list: &[Attribute]) -> Option<Attrs> {
    let mut a = Attrs::default();
    for x in list {
        if x.path().is_ident("cfg") || x.path().is_ident("cfg_attr") {
            return None;
        }
        if x.path().is_ident("derive") {
            x.parse_nested_meta(|m| {
                let id = &m.path.segments.last().unwrap().ident;
                a.serialize |= id == "Serialize";
                a.deserialize |= id == "Deserialize";
                Ok(())
            })
            .ok()?;
        }
        if x.path().is_ident("serde") {
            x.parse_nested_meta(|m| {
                if m.path.is_ident("transparent") {
                    a.transparent = true
                } else if m.path.is_ident("deny_unknown_fields") {
                    a.deny = true
                } else if m.path.is_ident("default") {
                    a.default = true
                } else if m.path.is_ident("rename") {
                    a.rename = Some(m.value()?.parse::<syn::LitStr>()?.value())
                } else if m.path.is_ident("alias") && a.alias.is_none() {
                    a.alias = Some(m.value()?.parse::<syn::LitStr>()?.value())
                } else if m.path.is_ident("rename_all") {
                    a.case = Some(m.value()?.parse::<syn::LitStr>()?.value())
                } else {
                    return Err(m.error("unsupported serde representation"));
                }
                Ok(())
            })
            .ok()?;
        }
    }
    Some(a)
}
fn ty(t: &Type) -> Option<String> {
    let Type::Path(p) = t else { return None };
    if p.qself.is_some() || p.path.segments.len() != 1 {
        return None;
    }
    let part = p.path.segments.first()?;
    let n = part.ident.to_string();
    match &part.arguments {
        PathArguments::None => match n.as_str() {
            "String" => Some("str".into()),
            "usize" => Some("u64".into()),
            "isize" => Some("i64".into()),
            "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64" | "bool" => Some(n),
            _ => None,
        },
        PathArguments::AngleBracketed(a)
            if a.args.len() == 1 && matches!(n.as_str(), "Option" | "Vec") =>
        {
            let GenericArgument::Type(t) = &a.args[0] else {
                return None;
            };
            Some(format!("{n}<{}>", ty(t)?))
        }
        _ => None,
    }
}
fn key(s: &str) -> Option<String> {
    if s.is_empty()
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:/".contains(&b))
    {
        return None;
    }
    Some(format!("{s:?}"))
}
fn rename(s: &str, case: Option<&str>, variant: bool) -> Option<String> {
    let snake = if variant {
        let mut out = String::new();
        for (i, c) in s.char_indices() {
            if i > 0 && c.is_uppercase() {
                out.push('_')
            }
            out.push(c.to_ascii_lowercase())
        }
        out
    } else {
        s.to_owned()
    };
    let pascal = || {
        snake
            .split('_')
            .filter(|w| !w.is_empty())
            .map(|w| format!("{}{}", w[..1].to_ascii_uppercase(), &w[1..]))
            .collect::<String>()
    };
    if !s.is_ascii() {
        return None;
    }
    Some(match case {
        None => s.into(),
        Some("snake_case") => snake.clone(),
        Some("kebab-case") => snake.replace('_', "-"),
        Some("SCREAMING_SNAKE_CASE") => snake.to_ascii_uppercase(),
        Some("SCREAMING-KEBAB-CASE") => snake.replace('_', "-").to_ascii_uppercase(),
        Some("lowercase") => {
            if variant {
                s.to_ascii_lowercase()
            } else {
                s.to_owned()
            }
        }
        Some("UPPERCASE") => s.to_ascii_uppercase(),
        Some("PascalCase") => {
            if variant {
                s.into()
            } else {
                pascal()
            }
        }
        Some("camelCase") => {
            let mut x = if variant { s.to_owned() } else { pascal() };
            x.get_mut(..1)?.make_ascii_lowercase();
            x
        }
        _ => return None,
    })
}
pub fn declaration(item: &Item) -> Option<(String, String)> {
    let (id, list) = match item {
        Item::Struct(s) if s.generics.params.is_empty() => (&s.ident, &s.attrs),
        Item::Enum(e) if e.generics.params.is_empty() => (&e.ident, &e.attrs),
        _ => return None,
    };
    let a = attrs(list)?;
    if !a.serialize || !a.deserialize || a.default || a.alias.is_some() {
        return None;
    }
    let name = id.unraw().to_string();
    let mut out = String::from("@derive(std.Json)\n");
    match item {
        Item::Struct(s) if a.transparent && s.fields.len() == 1 && !a.deny && a.case.is_none() => {
            let f = s.fields.iter().next()?;
            if f.attrs.iter().any(|v| !v.path().is_ident("doc")) {
                return None;
            }
            let t = ty(&f.ty)?;
            if t == "str" {
                out = "@derive(std.Json, std.Eq, std.Ord, std.Hash)\n".into()
            }
            out.push_str(&format!(
                "@std.Json(transparent)\npub struct {name} {{ pub value: {t} }}\n"
            ));
        }
        Item::Struct(s) if !a.transparent && matches!(s.fields, Fields::Named(_)) => {
            if a.deny {
                out.push_str("@std.Json(deny_unknown_fields)\n")
            }
            out.push_str(&format!("pub struct {name} {{\n"));
            for f in &s.fields {
                let label = f.ident.as_ref()?.unraw().to_string();
                let field = attrs(&f.attrs)?;
                if field.case.is_some() || field.deny || field.transparent {
                    return None;
                }
                let wire = field
                    .rename
                    .unwrap_or(rename(&label, a.case.as_deref(), false)?);
                let mut opts = vec![format!("rename: {}", key(&wire)?)];
                if let Some(alias) = field.alias {
                    opts.push(format!("alias: {}", key(&alias)?))
                }
                let ty = ty(&f.ty)?;
                if field.default && !ty.starts_with("Option<") {
                    opts.push("default: true".into())
                }
                out.push_str(&format!(
                    "    @std.Json({}) pub f_{label}: {ty}\n",
                    opts.join(", ")
                ));
            }
            out.push_str("}\n");
        }
        Item::Enum(e) if !a.transparent && !a.deny && !e.variants.is_empty() => {
            out.push_str(&format!("pub enum {name} {{\n"));
            for v in &e.variants {
                if !matches!(v.fields, Fields::Unit) || v.discriminant.is_some() {
                    return None;
                }
                let field = attrs(&v.attrs)?;
                if field.alias.is_some()
                    || field.case.is_some()
                    || field.default
                    || field.deny
                    || field.transparent
                {
                    return None;
                }
                let label = v.ident.unraw().to_string();
                let wire = field
                    .rename
                    .unwrap_or(rename(&label, a.case.as_deref(), true)?);
                out.push_str(&format!(
                    "    @std.Json(rename: {}) V{label},\n",
                    key(&wire)?
                ));
            }
            out.push_str("}\n");
        }
        _ => return None,
    }
    Some((name, out))
}

// Emit only the data declaration, original serde attributes and generated scalar
// inputs. Omit application code, custom derives and unrelated attribute macros.
fn sample(t: &Type, present: bool) -> String {
    let Type::Path(p) = t else { unreachable!() };
    let seg = &p.path.segments[0];
    match seg.ident.to_string().as_str() {
        "String" => r#""value-猫".to_owned()"#.to_string(),
        "bool" => present.to_string(),
        "Vec" | "Option" => {
            let PathArguments::AngleBracketed(a) = &seg.arguments else {
                unreachable!()
            };
            let GenericArgument::Type(inner) = &a.args[0] else {
                unreachable!()
            };
            match (seg.ident == "Vec", present) {
                (true, true) => format!("vec![{}]", sample(inner, true)),
                (true, false) => "vec![]".into(),
                (false, true) => format!("Some({})", sample(inner, true)),
                (false, false) => "None".into(),
            }
        }
        _ => {
            if present {
                "17".into()
            } else {
                "0".into()
            }
        }
    }
}
pub fn probe(item: &Item, ns: &str, id: usize) -> String {
    use quote::ToTokens;
    let mut record = item.clone();
    let keep = |a: &Attribute| a.path().is_ident("serde");
    let (name, expressions) = match &mut record {
        Item::Struct(s) => {
            s.attrs.retain(keep);
            s.vis = syn::Visibility::Inherited;
            for f in &mut s.fields {
                f.attrs.retain(keep);
                f.vis = syn::Visibility::Inherited;
            }
            let values = [true, false].map(|present| {
                let args = s
                    .fields
                    .iter()
                    .map(|f| {
                        let val = sample(&f.ty, present);
                        if let Some(field) = &f.ident {
                            format!("{field}: {val}")
                        } else {
                            val
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                match s.fields {
                    Fields::Named(_) => format!("{} {{ {args} }}", s.ident),
                    _ => format!("{}({args})", s.ident),
                }
            });
            (s.ident.unraw().to_string(), values.to_vec())
        }
        Item::Enum(e) => {
            e.attrs.retain(keep);
            e.vis = syn::Visibility::Inherited;
            let values = e
                .variants
                .iter_mut()
                .map(|v| {
                    v.attrs.retain(keep);
                    format!("{}::{}", e.ident, v.ident)
                })
                .collect::<Vec<_>>();
            (e.ident.unraw().to_string(), values)
        }
        _ => unreachable!(),
    };
    let mut src = format!(
        "mod r{id} {{ #[derive(serde::Serialize,serde::Deserialize)] {} pub fn probe() {{\n",
        record.to_token_stream()
    );
    for value in expressions {
        src.push_str(&format!("super::check({ns:?},{name:?}, {value});\n"));
    }
    src.push_str("} }\n");
    src
}
pub const PRELUDE: &str = r#"
fn check<T: serde::Serialize+serde::de::DeserializeOwned>(ns:&str,name:&str,value:T){
    let json=serde_json::to_string(&value).unwrap();
    let decoded:T=serde_json::from_str(&json).unwrap();
    assert_eq!(serde_json::to_string(&decoded).unwrap(),json);
    println!("{ns}\t{name}\t{json}");
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_wire_names() {
        let item=syn::parse_str(r#"#[derive(Serialize,Deserialize)] #[serde(rename_all="camelCase",deny_unknown_fields)] struct Foo{ some_name:Option<String>, #[serde(rename="type",alias="kind")] tag:String }"#).unwrap();
        let code = declaration(&item).unwrap().1;
        assert!(code.contains("rename: \"someName\""));
        assert!(code.contains("rename: \"type\", alias: \"kind\""));
        assert!(code.contains("deny_unknown_fields"));
    }
    #[test]
    fn refuse_unmodeled_serde_behavior() {
        for src in [
            "struct Foo(String);",
            "#[derive(Serialize,Deserialize)] struct Foo{#[serde(skip)] name:String}",
            "#[derive(Serialize,Deserialize)] enum E{A(String)}",
            "#[derive(Serialize,Deserialize)] #[serde(untagged)] enum E{A,B}",
        ] {
            assert!(declaration(&syn::parse_str(src).unwrap()).is_none());
        }
    }
}
