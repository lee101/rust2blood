//! Internally tagged extension envelopes with flattened untagged payloads.
//! The source contract includes the path validator, imports, derives and docs.
//! The TS and Draft 7 artifacts come from the checked Rust derives, with no
//! need to execute third-party Rust code while translating the workspace.
use heck::ToLowerCamelCase;
use quote::ToTokens;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
use syn::{Fields, Item, Type};
type Result<T> = std::result::Result<T, String>;
type Names = BTreeMap<String, String>;

pub fn accepts(deps: &[Value]) -> bool {
    let mut versions = BTreeMap::from([
        ("codex-utils-absolute-path", "*"),
        ("codex-utils-path-uri", "*"),
        ("serde", "^1"),
        ("serde_json", "^1.0.157"),
        ("schemars", "^0.8.22"),
        ("serde_with", "^3.17"),
        ("ts-rs", "^11"),
    ]);
    for dep in deps.iter().filter(|d| d["kind"] != "dev") {
        let Some(name) = dep["name"].as_str() else {
            return false;
        };
        let Some(version) = versions.remove(name) else {
            return false;
        };
        let features = if name == "serde" {
            json!(["rc", "derive"])
        } else {
            json!([])
        };
        if dep["req"] != version
            || dep["features"] != features
            || !dep["kind"].is_null()
            || !dep["target"].is_null()
            || !dep["rename"].is_null()
            || dep["optional"] != false
            || dep["uses_default_features"] != true
        {
            return false;
        }
        if version == "*" {
            if !dep["path"].is_string() {
                return false;
            }
        } else if dep["source"] != "registry+https://github.com/rust-lang/crates.io-index" {
            return false;
        }
    }
    versions.is_empty()
}
fn checked(text: &str, model: &str) -> Result<syn::File> {
    let parse = |s| syn::parse_file(s).map_err(|e| e.to_string());
    let file = parse(text)?;
    if file.to_token_stream().to_string() != parse(model)?.to_token_stream().to_string() {
        return Err("unrecognized extension item contract".into());
    }
    Ok(file)
}

fn ty(t: &Type) -> Result<String> {
    let Type::Path(p) = t else {
        return Err("unsupported item field".into());
    };
    let s = p.path.segments.last().ok_or("empty field path")?;
    let name = s.ident.to_string();
    match name.as_str() {
        "Option" | "Vec" | "Arc" | "Box" => {
            let syn::PathArguments::AngleBracketed(a) = &s.arguments else {
                return Err("missing field type".into());
            };
            let Some(syn::GenericArgument::Type(t)) = a.args.first() else {
                return Err("invalid field type".into());
            };
            let inner = ty(t)?;
            if name == "Option" || name == "Vec" {
                Ok(format!("{name}<{inner}>"))
            } else {
                Ok(inner)
            }
        }
        "LegacyAppPathString" | "EnvironmentPathUri" => Ok(format!("@PATH@.{name}")),
        "String" | "str" => Ok("str".into()),
        "JsonValue" | "Value" => Ok("std.json.Value".into()),
        "Map" => Ok("Map<str,std.json.Value>".into()),
        _ => Ok(name),
    }
}

fn codec(name: &str, reader: &str, rows: String) -> String {
    format!(
        r#"impl std.Json for {name} {{
    fn to_json(x: Self, mut out: [u8], mut at: u64) {{
        std.json.put(mut out, mut at, "{{")
        x.write_fields(mut out, mut at)
        std.json.put(mut out, mut at, "}}")
    }}
    fn from_json(bytes: [u8], mut at: u64) -> Self fails {{ std.json.Bad }} {{
        {name}.from_json_at(bytes, mut at, 0)?
    }}
    fn from_json_at(bytes: [u8], mut at: u64, depth: u64) -> Self fails {{ std.json.Bad }} {{
{rows}{reader}
    }}
    fn absent() -> Self fails {{ std.json.Bad }} {{ fail missing(0, "{name}") }}
}}
"#
    )
}

fn key(name: &str, comma: bool) -> String {
    let separator = if comma { "," } else { "" };
    format!("std.json.put(mut out, mut at, \"{separator}\\\"{name}\\\":\")\n")
}
#[derive(Clone, Default)]
struct Layout {
    keys: Vec<String>,
    required: usize,
}
fn layout(fields: &Fields, camel: bool) -> Option<Layout> {
    let mut row = Layout::default();
    for field in fields {
        let id = field.ident.as_ref()?.to_string();
        let attrs = field
            .attrs
            .iter()
            .filter(|a| a.path().is_ident("serde"))
            .map(|a| a.to_token_stream().to_string())
            .collect::<String>();
        if attrs.contains("(skip)") {
            continue;
        }
        if attrs.contains("flatten") {
            return None;
        }
        row.keys.push(
            renamed(&field.attrs, "rename")
                .unwrap_or_else(|| if camel { id.to_lower_camel_case() } else { id }),
        );
        // Option fields still require a slot in a sequence unless serde(default).
        if !attrs.contains("default") {
            row.required = row.keys.len()
        }
    }
    Some(row)
}
fn positional(name: &str, tag: &str, labels: &[String], arms: Vec<(String, Layout)>) -> String {
    if arms.is_empty() {
        return String::new();
    }
    let mut code="        let first = std.json.skip_ws(bytes, at)\n        if first < bytes.len && bytes[first] == 91 {\n            let row = Row.from_json_at(bytes, mut at, depth)?\n".to_owned();
    if tag.is_empty() {
        code += "            let label = \"\"\n"
    } else {
        code += &format!(
            "            if row.values.is_empty() {{ fail missing(at,\"tag\") }}\n            let label = variant(row.values[0], {labels:?}, {})?\n",
            name != "ExtensionItem"
        );
    }
    let mut other = false;
    for (
        label,
        Layout {
            keys: fields,
            required: n,
        },
    ) in arms
    {
        let ret = format!(
            "return std.json.decode<{name}>(object_row(row.values,{fields:?},{n},\"{tag}\",label)?)?"
        );
        if label == "_" {
            other = true;
            code += &format!("            {ret}\n")
        } else {
            code += &format!("            if label == \"{label}\" {{ {ret} }}\n")
        }
    }
    if !other {
        code += "            fail missing(at,\"known positional variant\")\n"
    }
    code += "        }\n";
    code
}
fn record(item: &syn::ItemStruct) -> Result<String> {
    let name = item.ident.to_string();
    let mut fields = String::new();
    let mut read = String::new();
    let mut write = String::new();
    let mut init = String::new();
    let mut preload = String::new();
    for f in &item.fields {
        let id = f.ident.as_ref().ok_or("named fields required")?.to_string();
        let wire = id.to_lower_camel_case();
        let kind = ty(&f.ty)?;
        fields += &format!("    pub {id}: {kind}\n");
        let attrs = f
            .attrs
            .iter()
            .filter(|a| a.path().is_ident("serde") || a.path().is_ident("serde_as"))
            .map(|a| a.to_token_stream().to_string())
            .collect::<String>();
        if attrs.contains("(skip)") {
            init += &format!("            {id}: .None,\n");
            continue;
        }
        if attrs.contains("flatten") {
            preload += &format!(
                "        let mut_{id} = at\n        let {id} = {kind}.from_json_at(bytes, mut mut_{id}, depth)?\n"
            );
            init += &format!("            {id}: move {id},\n");
            write += &format!(
                "        std.json.put(mut out, mut at, \",\")\n        x.{id}.write_fields(mut out, mut at)\n"
            );
            continue;
        }
        let mut attr = String::new();
        let mut read_kind = kind.clone();
        let rhs = if attrs.contains("DefaultOnError") {
            read_kind = "Option<std.json.Value>".into();
            format!("metadata(input.{id})")
        } else if attrs.contains("deserialize_saved_image_path") {
            format!("deserialize_saved_image_path(input.{id})?")
        } else {
            if attrs.contains("default") && kind.starts_with("Vec<") {
                attr = ", default: true".into()
            }
            format!("move input.{id}")
        };
        read += &format!("    @std.Json(rename: \"{wire}\"{attr}) {id}: {read_kind}\n");
        init += &format!("            {id}: {rhs},\n");
        let prefix = key(&wire, !write.is_empty());
        let guard = if attrs.contains("Option::is_none") {
            format!("x.{id} is .Some(_)")
        } else if attrs.contains("::is_empty") {
            format!("!x.{id}.is_empty()")
        } else {
            String::new()
        };
        if !guard.is_empty() {
            write += &format!("        if {guard} {{\n")
        }
        write += &format!("        {prefix}        x.{id}.to_json(mut out, mut at)\n");
        if !guard.is_empty() {
            write += "        }\n"
        }
    }
    let mut out = format!(
        "@derive(std.Eq)\npub struct {name} {{\n{fields}}}\n@derive(std.Json)\npriv struct Read{name} {{\n{read}}}\npriv fn {name}.write_fields(x: {name}, mut out: [u8], mut at: u64) {{\n{write}}}\n"
    );
    let rows = layout(&item.fields, true)
        .map(|r| positional(&name, "", &[], vec![("_".into(), r)]))
        .unwrap_or_default();
    out += &codec(
        &name,
        &format!(
            "{preload}        let input = Read{name}.from_json_at(bytes, mut at, depth)?\n        {name} {{\n{init}        }}"
        ),
        rows,
    );
    Ok(out)
}

fn renamed(attrs: &[syn::Attribute], key: &str) -> Option<String> {
    for a in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        let mut value = None;
        a.parse_nested_meta(|m| {
            if m.input.peek(syn::Token![=]) {
                let s = m.value()?.parse::<syn::LitStr>()?;
                if m.path.is_ident(key) {
                    value = Some(s.value())
                }
            }
            Ok(())
        })
        .ok()?;
        if value.is_some() {
            return value;
        }
    }
    None
}
fn enumeration(item: &syn::ItemEnum, layouts: &BTreeMap<String, Layout>) -> Result<String> {
    let name = item.ident.to_string();
    let tag = renamed(&item.attrs, "tag");
    let mut types = String::new();
    let mut variants = String::new();
    let mut reader = String::new();
    let mut writer = String::new();
    let mut ids = String::new();
    let mut fallback = format!("fail missing(at, \"{name}\")");
    let labels = item
        .variants
        .iter()
        .map(|v| {
            renamed(&v.attrs, "rename").unwrap_or_else(|| v.ident.to_string().to_lower_camel_case())
        })
        .collect::<Vec<_>>();
    let mut arms = vec![];
    if let Some(tag) = &tag {
        types += &format!(
            "@derive(std.Json)\npriv struct Tag{name} {{ @std.Json(rename: \"{tag}\") label: std.json.Value }}\n"
        );
        reader += &format!(
            "        let start = at\n        let header = Tag{name}.from_json_at(bytes, mut at, depth)?\n"
        );

        reader += &format!(
            "        let label = variant(header.label,{labels:?},{})?\n",
            name != "ExtensionItem"
        );
    }
    for v in &item.variants {
        let id = v.ident.to_string();
        let label = renamed(&v.attrs, "rename").unwrap_or_else(|| id.to_lower_camel_case());
        let mut put = String::new();
        if let Some(tag) = &tag {
            put += &key(tag, false);
            put += &format!("                \"{label}\".to_json(mut out, mut at)\n");
        }
        let (pattern, read) = match &v.fields {
            Fields::Unit => {
                variants += &format!("    {id},\n");
                arms.push(("_".into(), Layout::default()));
                fallback = format!(".{id}");
                (format!(".{id}"), String::new())
            }
            Fields::Unnamed(fs) => {
                let kind = ty(&fs.unnamed[0].ty)?;
                if let Some(row) = layouts.get(&kind) {
                    arms.push((label.clone(), row.clone()))
                }
                variants += &format!("    {id}({kind}),\n");
                ids += &format!("        .{id}(item) => item.id.clone(),\n");
                put += "                std.json.put(mut out, mut at, \",\")\n                payload.write_fields(mut out, mut at)\n";
                (
                    format!(".{id}(payload)"),
                    format!(
                        "            let pos = start\n            return .{id}({kind}.from_json_at(bytes, mut pos, depth)?)\n"
                    ),
                )
            }
            Fields::Named(fs) => {
                if tag.is_some()
                    && let Some(row) = layout(&v.fields, false)
                {
                    arms.push((label.clone(), row))
                }
                let helper = format!("Read{name}{id}");
                let mut field_types = vec![];
                let mut bindings = vec![];
                let mut values = vec![];
                types += &format!("@derive(std.Json)\npriv struct {helper} {{\n");
                for field in &fs.named {
                    let ident = field.ident.as_ref().ok_or("unnamed field")?.to_string();
                    let wire = renamed(&field.attrs, "rename").unwrap_or(ident.clone());
                    let kind = ty(&field.ty)?;
                    types += &format!("    @std.Json(rename: \"{wire}\") {ident}: {kind}\n");
                    field_types.push(format!("{ident}: {kind}"));
                    bindings.push(format!("{ident}: v_{ident}"));
                    values.push(format!("{ident}: move data.{ident}"));
                    put += &format!(
                        "                {}                v_{ident}.to_json(mut out, mut at)\n",
                        key(&wire, !put.is_empty())
                    );
                }
                types += "}\n";
                variants += &format!("    {id} {{ {} }},\n", field_types.join(", "));
                let pattern = format!(".{id} {{ {} }}", bindings.join(", "));
                let ctor = format!(".{id} {{ {} }}", values.join(", "));
                let read = if tag.is_some() {
                    format!(
                        "            let pos = start\n            let data = {helper}.from_json_at(bytes, mut pos, depth)?\n            return {ctor}\n"
                    )
                } else {
                    // Untagged variants try the same input in declaration order.
                    format!(
                        "        try {{\n            let pos = at\n            let data = {helper}.from_json_at(bytes, mut pos, depth)?\n            at = pos\n            return {ctor}\n        }} catch {{ _ => {{}} }}\n"
                    )
                };
                (pattern, read)
            }
        };
        writer += &format!("            {pattern} => {{\n                {put}            }},\n");
        if !read.is_empty() {
            if tag.is_some() {
                reader += &format!("        if label == \"{label}\" {{\n{read}        }}\n")
            } else {
                reader += &read
            }
        }
    }
    reader += &format!("        {fallback}");
    let mut code = format!(
        "{types}@derive(std.Eq)\npub enum {name} {{\n{variants}}}\npriv fn {name}.write_fields(x: {name}, mut out: [u8], mut at: u64) {{\n    match x {{\n{writer}    }}\n}}\n"
    );
    if !ids.is_empty() {
        code += &format!("pub fn {name}.id(x: {name}) -> str {{\n    match x {{\n{ids}    }}\n}}\n")
    }
    let rows = positional(&name, tag.as_deref().unwrap_or(""), &labels, arms);
    code += &codec(&name, &reader, rows);
    Ok(code)
}
pub fn translate(source: &Path, ns: &str, path_ns: &str, types: &mut Names) -> Result<String> {
    let root = source.parent().ok_or("missing extension package root")?;
    if source.file_name().and_then(|s| s.to_str()) != Some("lib.rs") {
        return Err("unexpected extension entry".into());
    }
    let contracts: Value =
        serde_json::from_str(include_str!("contracts.json")).map_err(|e| e.to_string())?;
    let mut out = format!("namespace {ns}\n\n{}", include_str!("common.blood"));
    let mut modules = vec![];
    let mut layouts = BTreeMap::new();
    for (module, model) in [
        ("lib", include_str!("lib.rs.in")),
        ("image_generation", include_str!("image_generation.rs.in")),
        ("sleep", include_str!("sleep.rs.in")),
        ("web_search", include_str!("web_search.rs.in")),
    ] {
        if module != "lib" && root.join(module).join("mod.rs").exists() {
            return Err("ambiguous item module".into());
        }
        let p = root.join(format!("{module}.rs"));
        let p = crate::cargo::inside(root, p.to_str().ok_or("bad module path")?)?;
        let source = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
        let file = checked(&source, model).map_err(|e| format!("{module}: {e}"))?;
        for item in &file.items {
            if let Item::Struct(s) = item
                && let Some(row) = layout(&s.fields, true)
            {
                layouts.insert(s.ident.to_string(), row);
            }
        }
        modules.push((module, file));
    }
    for (module, file) in modules {
        for item in file.items {
            let (name, code) = match item {
                Item::Struct(s) => (s.ident.to_string(), record(&s)?),
                Item::Enum(e) => (e.ident.to_string(), enumeration(&e, &layouts)?),
                _ => continue,
            };
            let key = if module == "lib" {
                name.clone()
            } else {
                format!("{module}::{name}")
            };
            types.insert(key, format!("{ns}.{name}"));
            out += &code;
            for (field, method) in [
                ("ts", "ts_decl"),
                ("inline", "ts_inline"),
                ("schema", "json_schema"),
            ] {
                let artifact = &contracts[&name][field];
                if artifact.is_null() {
                    return Err(format!("missing {name} contract"));
                }
                let value = artifact
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| artifact.to_string());
                let literal = if field == "schema" {
                    if value.contains("\"####") {
                        return Err("unsupported schema delimiter".into());
                    }
                    format!("r####\"{value}\"####")
                } else {
                    if value.contains('$') {
                        return Err("unsupported TS interpolation".into());
                    }
                    format!("{value:?}")
                };
                out += &format!("pub fn {name}.{method}() -> str {{ {literal} }}\n");
            }
        }
    }
    Ok(out.replace("@PATH@", path_ns))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_drift_before_reusing_contracts() {
        let image = include_str!("image_generation.rs.in");
        let search = include_str!("web_search.rs.in");
        for (src, needle) in [
            (image, "#[serde(skip)]"),
            (image, "#[serde(flatten)]"),
            (image, "path.to_inferred_path_uri().is_none()"),
            (image, "serde_with::DefaultOnError"),
            (search, "#[serde(other)]"),
            (search, "Option<Vec<JsonValue>>"),
        ] {
            assert!(checked(src, src).is_ok());
            let changed = src.replace(needle, "false");
            assert_ne!(src, changed);
            assert!(checked(&changed, src).is_err())
        }
    }
    #[test]
    fn emit_variant_tags_and_fields_from_syntax() {
        let e: syn::ItemEnum = syn::parse_quote! {
            #[serde(tag="kind")]
            enum Event { #[serde(rename="notes.edit")] Edit(notes::EditItem) }
        };
        let code = enumeration(&e, &BTreeMap::new()).unwrap();
        assert!(code.contains("label == \"notes.edit\""));
        assert!(code.contains("Edit(EditItem)"));
        let s: syn::ItemStruct = syn::parse_quote! {
            pub struct EditItem { pub id:String,pub full_name:Option<Box<str>>,#[serde(skip)] pub secret:Option<String> }
        };
        let code = record(&s).unwrap();
        assert!(code.contains("rename: \"fullName\""));
        assert!(code.contains("secret: .None"));
        assert!(!code.contains("x.secret"));
    }
}
