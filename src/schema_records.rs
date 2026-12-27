//! Translate a Serde data module with a custom ordered reduction, flattened
//! string maps, unit enum queries and defaulted draft-07 configuration records.
use quote::{ToTokens, quote};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use syn::{Attribute, Item, Type};
type R<T> = Result<T, String>;

fn docs(attrs: &[Attribute]) -> R<String> {
    let mut lines = vec![];
    for a in attrs.iter().filter(|a| a.path().is_ident("doc")) {
        let syn::Meta::NameValue(n) = &a.meta else {
            return Err("expected docs".into());
        };
        let syn::Expr::Lit(l) = &n.value else {
            return Err("expected literal docs".into());
        };
        let syn::Lit::Str(s) = &l.lit else {
            return Err("expected text docs".into());
        };
        lines.push(s.value().trim().to_owned());
    }
    Ok(lines.join(" "))
}
fn derives(attrs: &[Attribute]) -> R<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for a in attrs {
        if a.path().is_ident("doc") || a.path().is_ident("serde") {
            continue;
        }
        if !a.path().is_ident("derive") {
            return Err("unsupported data attribute".into());
        }
        for path in a
            .parse_args_with(
                syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
            )
            .map_err(|e| e.to_string())?
        {
            let name = path
                .segments
                .last()
                .ok_or("missing derive")?
                .ident
                .to_string();
            if !(path.is_ident(name.as_str())
                || (path.segments.len() == 2
                    && path.segments[0].ident == "serde"
                    && matches!(name.as_str(), "Serialize" | "Deserialize")))
                || !matches!(
                    name.as_str(),
                    "Copy"
                        | "Eq"
                        | "PartialEq"
                        | "Default"
                        | "Debug"
                        | "Clone"
                        | "JsonSchema"
                        | "Deserialize"
                        | "Serialize"
                )
                || !out.insert(name)
            {
                return Err("unsupported data derive".into());
            }
        }
    }
    if !["Clone", "Serialize", "Deserialize", "Eq", "PartialEq"]
        .iter()
        .all(|s| out.contains(*s))
    {
        return Err("missing record traits".into());
    }
    Ok(out)
}
fn schema(name: &str, mut value: Value) -> R<String> {
    value["$schema"] = json!("http://json-schema.org/draft-07/schema#");
    value["title"] = json!(name);
    let encoded = value.to_string();
    if encoded.contains("\"##") {
        return Err("unsupported raw schema delimiter".into());
    }
    Ok(format!(
        "pub fn {name}.json_schema() -> str {{ r##\"{encoded}\"## }}\n"
    ))
}
fn shape(ty: &Type) -> R<(String, String)> {
    let Type::Path(p) = ty else {
        return Err("expected container".into());
    };
    let seg = p.path.segments.last().ok_or("expected container")?;
    let syn::PathArguments::AngleBracketed(args) = &seg.arguments else {
        return Err("missing arguments".into());
    };
    let Some(syn::GenericArgument::Type(Type::Path(inner))) = args.args.last() else {
        return Err("missing element".into());
    };
    let id = inner.path.get_ident().ok_or("expected local element")?;
    let outer = &seg.ident;
    let expected = if outer == "BTreeMap" {
        quote!(BTreeMap<String,#id>)
    } else {
        quote!(#outer<#id>)
    };
    if ty.to_token_stream().to_string() != expected.to_string() {
        return Err("unsupported container".into());
    }
    Ok((outer.to_string(), id.to_string()))
}
fn config(s: &syn::ItemStruct, enums: &BTreeMap<String, Value>) -> R<String> {
    let name = s.ident.to_string();
    let mut properties = json!({});
    let mut defs = json!({});
    let mut init = vec![];
    for field in &s.fields {
        let key = field
            .ident
            .as_ref()
            .ok_or("expected named field")?
            .to_string();
        let (container, id) = shape(&field.ty)?;
        let (mut prop, default) = match (container.as_str(), id.as_str()) {
            ("Vec", "String") => (
                json!({"default":[],"type":"array","items":{"type":"string"}}),
                "[]",
            ),
            ("Vec", item) if enums.contains_key(item) => {
                defs[item] = enums[item].clone();
                (
                    json!({"default":[],"type":"array","items":{"$ref":format!("#/definitions/{item}")}}),
                    "[]",
                )
            }
            ("Option", "String") => (json!({"type":["string","null"]}), ".None"),
            _ => return Err("unsupported defaulted config field".into()),
        };
        let description = docs(&field.attrs)?;
        if !description.is_empty() {
            prop["description"] = json!(description)
        }
        properties[&key] = prop;
        init.push(format!("f_{key}: {default}"));
    }
    let mut root = json!({"description":docs(&s.attrs)?,"type":"object","properties":properties,"additionalProperties":false});
    if defs != json!({}) {
        root["definitions"] = defs
    }
    Ok(format!(
        "pub fn {name}.default() -> {name} {{ {name} {{ {} }} }}\n{}",
        init.join(", "),
        schema(&name, root)?
    ))
}

fn flattened(s: &syn::ItemStruct, enums: &BTreeSet<String>) -> R<String> {
    let owner = &s.ident;
    let f = s.fields.iter().next().ok_or("empty map wrapper")?;
    let key = f.ident.as_ref().ok_or("unnamed map")?;
    let (container, value) = shape(&f.ty)?;
    if container != "BTreeMap"
        || !enums.contains(&value)
        || s.fields.len() != 1
        || f.attrs.len() != 1
        || f.attrs[0].to_token_stream().to_string() != quote!(#[serde(flatten)]).to_string()
        || s.attrs.iter().any(|a| a.path().is_ident("serde"))
    {
        return Err("unsupported flattened map".into());
    }
    Ok(format!(
        r#"@derive(std.Json)
@std.Json(transparent)
priv struct Wire_{owner} {{ value: Map<str, {value}> }}
@derive(std.Eq)
pub struct {owner} {{ pub {key}: Map<str, {value}> }}
pub fn {owner}.default() -> {owner} {{ {owner} {{ {key}: Map.new<str, {value}>() }} }}
priv fn sorted_{owner}(values: Map<str, {value}>) -> Map<str, {value}> {{
    let keys = values.keys()
    keys.sort()
    let result = Map.new<str, {value}>()
    for k in keys {{
        if values.lookup(k) is .Some(v) {{ result.insert(k.clone(), v) }}
    }}
    move result
}}
impl std.Json for {owner} {{
    fn to_json(x: Self, mut out: [u8], mut at: u64) {{
        let sorted = sorted_{owner}(x.{key})
        sorted.to_json(mut out, mut at)
    }}
    fn from_json(bytes: [u8], mut at: u64) -> Self fails {{ std.json.Bad }} {{
        {owner}.from_json_at(bytes, mut at, 0)?
    }}
    fn from_json_at(bytes: [u8], mut at: u64, depth: u64) -> Self fails {{ std.json.Bad }} {{
        let input = Wire_{owner}.from_json_at(bytes, mut at, depth)?
        {owner} {{ {key}: sorted_{owner}(input.value) }}
    }}
    fn absent() -> Self fails {{ std.json.Bad }} {{
        fail std.json.Bad {{ at: 0, expected: "object", found: .Missing }}
    }}
}}
"#
    ))
}

pub fn translate(file: &syn::File, ns: &str) -> R<String> {
    let mut custom = file.items.iter().filter_map(|i| match i {
        Item::Impl(b)
            if b.trait_
                .as_ref()
                .is_some_and(|(_, p, _)| p.is_ident("Serialize")) =>
        {
            Some(b.self_ty.to_token_stream().to_string())
        }
        _ => None,
    });
    let owner = custom.next().ok_or("missing ordered record")?;
    if custom.next().is_some() {
        return Err("ambiguous ordered record".into());
    }
    let reduction = crate::keyed_max::wire(file, ns, &owner)?;
    let mut out = reduction.code;
    let mut local = BTreeSet::new();
    let mut enums = BTreeSet::new();
    let mut schemas = BTreeMap::new();
    let mut pending = vec![];
    let mut methods = vec![];
    let mut traits = 0;
    for i in &file.items {
        match i {
            Item::Use(u)
                if [
                    "schemars::JsonSchema",
                    "serde::Deserialize",
                    "serde::Deserializer",
                    "serde::Serialize",
                    "serde::Serializer",
                    "std::collections::BTreeMap",
                ]
                .iter()
                .any(|path| {
                    format!("use{path};") == u.to_token_stream().to_string().replace(' ', "")
                }) => {}
            Item::Enum(e) => {
                let name = e.ident.to_string();
                if !local.insert(name.clone()) {
                    return Err("duplicate declaration".into());
                }
                enums.insert(name.clone());
                if name == reduction.rank {
                    continue;
                }
                let ds = derives(&e.attrs)?;
                if !ds.contains("Copy")
                    || ds.contains("Default")
                    || e.variants.iter().any(|v| {
                        !matches!(v.fields, syn::Fields::Unit)
                            || !v.attrs.iter().all(|a| a.path().is_ident("doc"))
                    })
                {
                    return Err("unsupported data enum".into());
                }
                let (_, decl) = crate::wire::declaration(i).ok_or("unknown enum representation")?;
                out += &decl.replacen("@derive(std.Json)", "@derive(Copy, std.Eq, std.Json)", 1);
                if ds.contains("JsonSchema") {
                    let values = crate::wire::unit_names(e).ok_or("unknown enum names")?;
                    let value =
                        json!({"description":docs(&e.attrs)?,"type":"string","enum":values});
                    out += &schema(&name, value.clone())?;
                    schemas.insert(name, value);
                }
            }
            Item::Struct(s) => {
                let name = s.ident.to_string();
                if !local.insert(name.clone()) {
                    return Err("duplicate declaration".into());
                }
                if name != owner && name != reduction.row {
                    pending.push(s)
                }
            }
            Item::Impl(b)
                if b.trait_.is_some() && b.self_ty.to_token_stream().to_string() == owner =>
            {
                traits += 1
            }
            Item::Impl(b) if b.trait_.is_none() => {
                let name = b.self_ty.to_token_stream().to_string();
                if name == owner {
                    if !matches!(&b.items[..], [syn::ImplItem::Fn(_)]) {
                        return Err("unsupported ordered map member".into());
                    }
                    continue;
                }
                for member in &b.items {
                    let syn::ImplItem::Fn(f) = member else {
                        return Err("unknown enum member".into());
                    };
                    methods.push((name.clone(), f.sig.ident.to_string()));
                }
            }
            _ => return Err("unexpected data module item".into()),
        }
    }
    if traits != 2 {
        return Err("unexpected custom trait count".into());
    }
    for s in pending {
        let ds = derives(&s.attrs)?;
        if ds.contains("Copy") || !s.generics.params.is_empty() || s.generics.where_clause.is_some()
        {
            return Err("unsupported record".into());
        }
        if s.fields.iter().any(|f| {
            f.attrs
                .iter()
                .any(|a| a.to_token_stream().to_string().contains("flatten"))
        }) {
            if !ds.contains("Default") || ds.contains("JsonSchema") {
                return Err("unexpected map traits".into());
            }
            out += &flattened(s, &enums)?;
        } else {
            if ds.contains("Default") != ds.contains("JsonSchema") {
                return Err("unexpected config traits".into());
            }
            out += &crate::wire::module_record(s, &local, ds.contains("Default"))
                .ok_or("unsupported data fields")?;
            if ds.contains("JsonSchema") {
                out += &config(s, &schemas)?
            }
        }
    }
    for (name, method) in methods {
        if !enums.contains(&name) {
            return Err("expected enum query".into());
        }
        let decl = crate::methods::select(file, ns, &name, &method)?;
        let (_, body) = decl.split_once("\npub fn ").ok_or("expected method")?;
        out += "\npub fn ";
        out += body;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omit_false_keeps_required_boolean_decoder() {
        let input = r#"#[derive(Serialize,Deserialize)]
            #[serde(rename_all="camelCase")]
            struct Flags {
                #[serde(default,skip_serializing_if="std::ops::Not::not")]
                use_proxy:bool,
                allow:bool,
            }"#;
        let emit = |src: &str| {
            crate::wire::module_record(&syn::parse_str(src).unwrap(), &BTreeSet::new(), false)
        };
        let decl = emit(input).unwrap();
        assert!(decl.contains(r#"rename: "useProxy", default: true) pub f_use_proxy: bool"#));
        assert!(
            decl.contains(r#"rename: "useProxy", omit_empty: true) pub f_use_proxy: Option<bool>"#)
        );
        assert!(decl.contains("if x.f_use_proxy { .Some(true) } else { .None }"));
        assert!(emit(&input.replace("default,", "")).is_none());
        assert!(emit(&input.replace("Not::not", "Not::other")).is_none());
    }

    #[test]
    fn schema_uses_rust_docs_and_declared_enum_names() {
        let e: syn::ItemEnum = syn::parse_quote! {
            #[serde(rename_all="snake_case")]
            enum Kind { UnixSocket, Domain }
        };
        assert_eq!(
            crate::wire::unit_names(&e).unwrap(),
            ["unix_socket", "domain"]
        );
        let item: syn::ItemStruct = syn::parse_quote! {
            /// Test config.
            struct Config {
                /// This is
                /// one sentence.
                enabled:Vec<Kind>,
                label:Option<String>,
            }
        };
        let schemas = BTreeMap::from([(
            "Kind".into(),
            json!({"type":"string","enum":["unix_socket","domain"]}),
        )]);
        let out = config(&item, &schemas).unwrap();
        assert!(out.contains("This is one sentence."));
        assert!(out.contains("#/definitions/Kind"));
        assert!(out.contains("f_enabled: [], f_label: .None"));
        assert!(config(&item, &BTreeMap::new()).is_err());
    }
}
