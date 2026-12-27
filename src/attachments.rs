//! Lower serde records, tagged metadata, and the inline implementation of
//! the attachment store. Validate the future bodies and privacy-sensitive
//! Debug implementations together before specializing their execution.
use quote::ToTokens;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write;
use syn::{File, Item, Type, visit_mut::VisitMut};

const STORE: &str = include_str!("attachments.rs.in");
pub fn accepts(deps: &[Value]) -> bool {
    let mut active = deps.iter().filter(|d| d["kind"] != "dev");
    active.clone().count() == 2
        && active.all(|d| {
            let Some(req) = d["req"].as_str() else {
                return false;
            };
            let supported = match d["name"].as_str() {
                Some("serde") => {
                    (req == "^1" || req.starts_with("^1."))
                        && d["features"].as_array().is_some_and(|a| {
                            a.iter().any(|v| v == "derive")
                                && a.iter().all(|v| v == "derive" || v == "rc")
                        })
                }
                Some("tracing") => {
                    req.starts_with("^0.1.") && d["features"] == serde_json::json!([])
                }
                _ => false,
            };
            supported
                && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                && d["rename"].is_null()
                && d["kind"].is_null()
                && d["target"].is_null()
                && d["uses_default_features"] == true
                && d["optional"] == false
        })
}
struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}

fn ty(t: &Type) -> Result<String, String> {
    match t {
        Type::Reference(r) if r.mutability.is_none() => ty(&r.elem),
        Type::Path(p) if p.qself.is_none() && p.path.segments.len() == 1 => {
            let part = &p.path.segments[0];
            let name = part.ident.to_string();
            let name = match name.as_str() {
                "String" => "str",
                "HashMap" => "Map",
                s => s,
            };
            match &part.arguments {
                syn::PathArguments::None => Ok(name.into()),
                syn::PathArguments::AngleBracketed(a) => {
                    let args = a
                        .args
                        .iter()
                        .filter(|v| !matches!(v, syn::GenericArgument::Lifetime(_)))
                        .map(|v| match v {
                            syn::GenericArgument::Type(t) => ty(t),
                            _ => Err("unsupported attachment type argument".into()),
                        })
                        .collect::<Result<Vec<_>, String>>()?;
                    Ok(if args.is_empty() {
                        name.into()
                    } else {
                        format!("{name}<{}>", args.join(", "))
                    })
                }
                _ => Err("unsupported attachment signature".into()),
            }
        }
        _ => Err("unsupported attachment type".into()),
    }
}

fn fields(f: &syn::Fields, record: bool) -> Result<String, String> {
    let mut out = String::new();
    for field in f {
        if field.attrs.iter().any(|a| a.path().is_ident("serde")) {
            out.push_str("@std.Json(omit_empty: true) ");
        }
        if record {
            out.push_str(if matches!(field.vis, syn::Visibility::Public(_)) {
                "pub "
            } else {
                "priv "
            });
        }
        if let Some(id) = &field.ident {
            write!(out, "{id}: ").unwrap();
        }
        write!(out, "{}, ", ty(&field.ty)?).unwrap();
    }
    Ok(out.trim_end_matches(", ").to_owned())
}

pub fn translate(
    mut file: File,
    ns: &str,
    types: &mut BTreeMap<String, String>,
) -> Result<String, String> {
    StripDocs.visit_file_mut(&mut file);
    let expected = syn::parse_file(STORE).map_err(|e| e.to_string())?;
    if file.to_token_stream().to_string() != expected.to_token_stream().to_string() {
        return Err("unsupported attachment store, wire or redaction behavior".into());
    }
    let mut out = format!(
        "namespace {ns}\n\n@derive(Copy, std.Eq)\npub struct Duration {{ pub secs: u64, pub nanos: u32 }}\n"
    );
    for item in &file.items {
        let (name, attrs) = match item {
            Item::Struct(s) => (&s.ident, &s.attrs),
            Item::Enum(e) => (&e.ident, &e.attrs),
            _ => continue,
        };
        types.insert(name.to_string(), format!("{ns}.{name}"));
        let derives = attrs
            .iter()
            .filter(|a| a.path().is_ident("derive"))
            .flat_map(|a| {
                a.parse_args_with(
                    syn::punctuated::Punctuated::<syn::Ident, syn::Token![,]>::parse_terminated,
                )
                .unwrap()
            })
            .map(|i| i.to_string())
            .collect::<Vec<_>>();
        let has = |s: &str| derives.iter().any(|d| d == s);
        let mut flags = vec![];
        if has("Copy") {
            flags.push("Copy");
        }
        if has("Eq") {
            flags.push("std.Eq");
        }
        if has("Serialize") {
            flags.push("std.Json");
        }
        if !flags.is_empty() {
            writeln!(out, "@derive({})", flags.join(", ")).unwrap();
        }
        match item {
            Item::Struct(s) => {
                writeln!(out, "pub struct {name} {{ {} }}", fields(&s.fields, true)?).unwrap();
                if has("Default") {
                    let empty = s
                        .fields
                        .iter()
                        .map(|f| format!("{}: .None", f.ident.as_ref().unwrap()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    writeln!(
                        out,
                        "pub fn {name}.default() -> {name} {{ {name} {{ {empty} }} }}"
                    )
                    .unwrap();
                }
            }
            Item::Enum(e) => {
                let tagged = attrs.iter().any(|a| a.path().is_ident("serde"));
                if tagged {
                    writeln!(out, "@std.Json(tag: \"kind\")").unwrap();
                }
                writeln!(out, "pub enum {name} {{").unwrap();
                for v in &e.variants {
                    let id = &v.ident;
                    if tagged {
                        write!(
                            out,
                            "    @std.Json(rename: \"{}\") ",
                            id.to_string().to_lowercase()
                        )
                        .unwrap();
                    }
                    match &v.fields {
                        syn::Fields::Unit => writeln!(out, "    {id},"),
                        syn::Fields::Named(_) => {
                            writeln!(out, "    {id} {{ {} }},", fields(&v.fields, false)?)
                        }
                        syn::Fields::Unnamed(f) => writeln!(
                            out,
                            "{id} {{ @std.Json(flatten: true) value: {} }},",
                            ty(&f.unnamed[0].ty)?
                        ),
                    }
                    .unwrap();
                }
                out.push_str("}\n");
            }
            _ => unreachable!(),
        }
    }
    out.push_str(include_str!("attachments.blood"));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_partial_or_unsafe_stores() {
        let lower = |s: &str| {
            translate(
                syn::parse_file(s).unwrap(),
                "test_store",
                &mut BTreeMap::new(),
            )
        };
        assert!(lower(STORE).unwrap().contains("pub enum UploadResult"));
        for (a, b) in [
            ("<redacted>", "bytes"),
            ("async { true }", "async { false }"),
            ("self.upload(request)", "panic!()"),
            (
                "AttachmentStoreErrorKind::NotFound",
                "AttachmentStoreErrorKind::Backend",
            ),
            ("Option<u32>", "Option<u16>"),
            ("skip_all", "skip(request)"),
            ("lowercase", "UPPERCASE"),
        ] {
            assert!(lower(&STORE.replace(a, b)).is_err(), "{a}");
        }
    }
}
