//! Explicit field projections let ports consume a subset of a Serde wire object.
use std::collections::BTreeSet;
use syn::{GenericArgument, Item, PathArguments, Type};

pub fn generate(
    file: &syn::File,
    ns: &str,
    name: &str,
    fields: &[String],
) -> Result<String, String> {
    if let Some((owner, variant)) = name.split_once("::") {
        let mut variants =
            file.items
                .iter()
                .filter_map(|item| match item {
                    Item::Enum(e)
                        if e.ident == owner
                            && e.generics.params.is_empty()
                            && !e.attrs.iter().any(|a| {
                                a.path().is_ident("cfg") || a.path().is_ident("cfg_attr")
                            }) =>
                    {
                        Some(e)
                    }
                    _ => None,
                })
                .flat_map(|e| &e.variants)
                .filter(|v| v.ident == variant);
        let v = variants.next().ok_or("missing variant")?;
        if variants.next().is_some()
            || !matches!(v.fields, syn::Fields::Named(_))
            || v.attrs.iter().any(|a| {
                a.path().is_ident("cfg")
                    || a.path().is_ident("cfg_attr")
                    || a.path().is_ident("serde")
            })
        {
            return Err("unsupported variant".into());
        }
        return emit(&v.fields, ns, variant, fields);
    }
    let mut types = file.items.iter().filter_map(|item| match item {
        Item::Struct(s) if s.ident == name => Some(s),
        _ => None,
    });
    let s = types.next().ok_or("missing struct")?;
    if types.next().is_some()
        || !s.generics.params.is_empty()
        || s.attrs.iter().any(|a| {
            a.path().is_ident("serde") || a.path().is_ident("cfg_attr") || a.path().is_ident("cfg")
        })
    {
        return Err("unsupported struct attributes, generics or duplicate".into());
    }
    emit(&s.fields, ns, name, fields)
}
fn emit(members: &syn::Fields, ns: &str, name: &str, fields: &[String]) -> Result<String, String> {
    if fields.is_empty() {
        return Err("select at least one field".into());
    }
    let mut defs = Vec::new();
    let mut exprs = Vec::new();
    let mut seen = BTreeSet::new();
    for field in fields {
        let f = members
            .iter()
            .find(|f| f.ident.as_ref().is_some_and(|n| n == field))
            .ok_or_else(|| format!("unknown field {field}"))?;
        let mut key = field.clone();
        let mut default = false;
        for a in &f.attrs {
            if a.path().is_ident("serde") {
                a.parse_nested_meta(|m| {
                    if m.path.is_ident("rename") {
                        key = m.value()?.parse::<syn::LitStr>()?.value();
                        Ok(())
                    } else if m.path.is_ident("default") {
                        default = true;
                        Ok(())
                    } else if m.path.is_ident("skip_serializing_if") {
                        // Read projections never run serialization predicates.
                        m.value()?.parse::<syn::LitStr>()?;
                        Ok(())
                    } else {
                        Err(m.error("unsupported serde field transformation"))
                    }
                })
                .map_err(|e| e.to_string())?;
            } else if !a.path().is_ident("doc") && !a.path().is_ident("ts") {
                return Err(format!(
                    "conditional or unsupported field attribute on {field}"
                ));
            }
        }
        if !seen.insert(key.clone()) {
            return Err("duplicate JSON key".into());
        }
        let mut ty = &f.ty;
        let mut optional = false;
        if let Type::Path(p) = ty
            && p.path.segments.len() == 1
            && p.path.segments[0].ident == "Option"
            && let PathArguments::AngleBracketed(a) = &p.path.segments[0].arguments
            && a.args.len() == 1
            && let GenericArgument::Type(t) = &a.args[0]
        {
            ty = t;
            optional = true;
        }
        let Type::Path(path) = ty else {
            return Err("expected scalar".into());
        };
        let ident = path
            .path
            .get_ident()
            .ok_or("unsupported scalar type")?
            .to_string();
        let (scalar, zero) = match ident.as_str() {
            "String" => ("str", "\"\""),
            "i64" | "u64" | "f64" => (ident.as_str(), "0"),
            "bool" => ("bool", "false"),
            _ => return Err(format!("unsupported projection of {ident}")),
        };
        let quoted = format!("{:?}", key.replace('$', "$$"));
        let (blood, expr) = if optional {
            (
                format!("Option<{scalar}>"),
                format!("obj.opt_{scalar}({quoted})?"),
            )
        } else if default {
            (scalar.into(), format!("obj.{scalar}_or({quoted}, {zero})?"))
        } else {
            (
                scalar.into(),
                format!("obj.field({quoted})?.as_{scalar}()?"),
            )
        };
        defs.push(format!("pub f_{field}: {blood}"));
        exprs.push(format!("f_{field}: {expr}"));
    }
    let copy = if defs
        .iter()
        .any(|d| d.contains(": str") || d.contains("<str>"))
    {
        ""
    } else {
        "@derive(Copy) "
    };
    Ok(format!(
        "namespace {ns}\n\n{copy}pub struct {name}Fields {{ {} }}\n\npub fn decode(obj: std.json.Cursor) -> {name}Fields fails {{ std.json.Bad }} {{\n    {name}Fields {{ {} }}\n}}\n",
        defs.join(", "),
        exprs.join(", ")
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection() {
        let f=syn::parse_file(r#"struct Event { #[serde(rename="type")] kind:String, delta:Option<String>, #[serde(default)] n:i64, #[serde(flatten)] other:Foo }"#).unwrap();
        let out = generate(
            &f,
            "fixture",
            "Event",
            &["kind".into(), "n".into(), "delta".into()],
        )
        .unwrap();
        assert!(out.contains("field(\"type\")?.as_str()"));
        assert!(out.contains("i64_or(\"n\", 0)"));
        assert!(out.contains("opt_str(\"delta\")"));
        for field in ["other", "missing"] {
            assert!(generate(&f, "fixture", "Event", &[field.into()]).is_err())
        }
    }

    #[test]
    fn read_projection_ignores_output_metadata_but_not_custom_decoders() {
        let f = syn::parse_file(
            r#"enum Item { Call {
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                namespace: Option<String>,
                #[serde(with = "WireId")] id: Option<String>,
            } }"#,
        )
        .unwrap();
        let code = generate(&f, "calls", "Item::Call", &["namespace".into()]).unwrap();
        assert!(code.contains("f_namespace: obj.opt_str(\"namespace\")?"));
        assert!(generate(&f, "calls", "Item::Call", &["id".into()]).is_err());
    }

    #[test]
    fn variant_selection_requires_existing_fields() {
        let f = syn::parse_file("enum Item { Call { id: String, args: String }, End }").unwrap();
        let code = generate(&f, "calls", "Item::Call", &["id".into()]).unwrap();
        assert!(code.contains("pub f_id: str"));
        assert!(!code.contains("args"));
        assert!(generate(&f, "calls", "Item::End", &["id".into()]).is_err());
    }
}
