//! Lower generated, two-level Serde model libraries. Both public submodules
//! and individual reexports retain their Rust paths in the linker.
use quote::ToTokens;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use syn::{Item, Visibility};
type Result<T> = std::result::Result<T, String>;
type Names = BTreeMap<String, String>;
fn tokens(node: &impl ToTokens) -> String {
    node.to_token_stream().to_string().replace(' ', "")
}
pub fn accepts(deps: &[Value]) -> bool {
    deps.iter().filter(|d| d["kind"] != "dev").all(|d| {
        d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
            && d["kind"].is_null()
            && d["rename"].is_null()
            && d["target"].is_null()
            && d["optional"] == false
            && d["uses_default_features"] == true
            && d["req"]
                == if d["name"] == "serde_with" {
                    "^3"
                } else {
                    "^1"
                }
            && d["features"]
                == if d["name"] == "serde" {
                    json!(["derive"])
                } else {
                    json!([])
                }
    })
}
fn read(dir: &Path, path: &Path, target: &crate::target::Target) -> Result<Vec<Item>> {
    let path = crate::cargo::inside(dir, path.to_str().ok_or("bad model path")?)?;
    let mut file = syn::parse_file(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    target.resolve(&mut file)?;
    if !file.attrs.is_empty() {
        return Err("model module attributes".into());
    }
    Ok(file.items)
}
pub fn translate(
    file: syn::File,
    source: &Path,
    dir: &Path,
    target: &crate::target::Target,
    ns: &str,
    exports: &mut Names,
) -> Result<String> {
    let base = source.parent().ok_or("missing src")?;
    if file.items.len() != 1
        || tokens(&file.items[0]) != "pubmodmodels;"
        || base.join("models.rs").exists()
        || file.attrs.iter().any(|a| !a.path().is_ident("allow"))
    {
        return Err("expected generated models root".into());
    }
    let base = base.join("models");
    let mut modules = BTreeMap::new();
    let mut reexports = BTreeSet::new();
    for item in read(dir, &base.join("mod.rs"), target)? {
        match item {
            Item::Mod(m)
                if m.attrs.is_empty()
                    && m.content.is_none()
                    && m.unsafety.is_none()
                    && matches!(tokens(&m.vis).as_str(), "pub" | "pub(crate)") =>
            {
                let name = m.ident.to_string();
                if base.join(&name).join("mod.rs").exists()
                    || modules
                        .insert(name, matches!(m.vis, Visibility::Public(_)))
                        .is_some()
                {
                    return Err("ambiguous model module".into());
                }
            }
            Item::Use(u)
                if matches!(u.vis, Visibility::Public(_))
                    && u.attrs.is_empty()
                    && u.leading_colon.is_none() =>
            {
                reexports.insert(tokens(&u.tree));
            }
            _ => return Err("unsupported model module item".into()),
        }
    }
    let mut items = Vec::new();
    let mut origins = Names::new();
    for (module, public) in modules {
        let leaf = read(dir, &base.join(format!("{module}.rs")), target)?;
        let mut imports = BTreeSet::new();
        for item in leaf {
            let id = match &item {
                Item::Use(u)
                    if matches!(
                        tokens(u).as_str(),
                        "useserde::Serialize;" | "useserde::Deserialize;" | "usecrate::models;"
                    ) =>
                {
                    imports.insert(tokens(u));
                    continue;
                }
                Item::Struct(s)
                    if matches!(s.vis, Visibility::Public(_)) && tokens(&s.generics).is_empty() =>
                {
                    Some(&s.ident)
                }
                Item::Enum(e)
                    if matches!(e.vis, Visibility::Public(_)) && tokens(&e.generics).is_empty() =>
                {
                    Some(&e.ident)
                }
                Item::Impl(_) => None,
                _ => return Err(format!("unsupported item in {module}")),
            };
            if let Some(id) = id {
                let key = if public {
                    format!("models::{module}::{id}")
                } else if reexports.remove(&format!("self::{module}::{id}")) {
                    format!("models::{id}")
                } else {
                    return Err(format!("missing reexport {id}"));
                };
                if origins.insert(id.to_string(), module.clone()).is_some() {
                    return Err("duplicate model".into());
                }
                exports.insert(key, format!("{ns}.{id}"));
            }
            items.push((module.clone(), item));
        }
        if !imports.contains("useserde::Serialize;") || !imports.contains("useserde::Deserialize;")
        {
            return Err("missing serde imports".into());
        }
    }
    if !reexports.is_empty() || origins.is_empty() {
        return Err("unresolved model exports".into());
    }
    let mut out = format!("namespace {ns}\n");
    if items
        .iter()
        .any(|(_, item)| tokens(item).contains("std::collections::BTreeMap<"))
    {
        out += r#"priv fn write_sorted<T: std.Json>(m: Map<str, T>, mut out: [u8], mut at: u64) {
    let keys = m.keys()
    keys.sort_by { a, b => a.cmp(b) }
    std.json.put(mut out, mut at, "{")
    let first = true
    for key in keys {
        if !first { std.json.put(mut out, mut at, ",") }
        first = false
        key.to_json(mut out, mut at)
        std.json.put(mut out, mut at, ":")
        if m.get_view(key) is .Some(v) { std.Json.to_json<T>(v, mut out, mut at) }
    }
    std.json.put(mut out, mut at, "}")
}
"#;
    }
    let mut records = BTreeMap::new();
    for (module, item) in &items {
        match item {
            Item::Enum(e) => {
                let (_, decl) = crate::wire::declaration(item).ok_or("unsupported model enum")?;
                let defaults = e
                    .variants
                    .iter()
                    .filter(|v| v.attrs.iter().any(|a| a.path().is_ident("default")))
                    .collect::<Vec<_>>();
                let [default] = defaults.as_slice() else {
                    return Err("expected enum default".into());
                };
                let name = &e.ident;
                out += &format!(
                    "@derive(std.Eq, std.Hash, std.Ord, Copy)\n{decl}\npub fn {name}.default() -> {name} {{ .V{} }}\n",
                    default.ident
                );
            }
            Item::Struct(s) => {
                let fields = record(s, module, &origins, exports, &mut out)
                    .map_err(|e| format!("{}: {e}", s.ident))?;
                records.insert(s.ident.to_string(), fields);
            }
            _ => (),
        }
    }
    // Box is erased for model values. Reject any cycle that would then
    // require an infinitely large Blood record, including through Option.
    let mut pending: BTreeSet<_> = records.keys().map(String::as_str).collect();
    while !pending.is_empty() {
        let before = pending.clone();
        pending.retain(|n| {
            records[*n].iter().any(|field| {
                let ty = inner(&field.ty, "Option")
                    .or_else(|| inner(&field.ty, "std.FieldPatch"))
                    .unwrap_or(&field.ty);
                before.contains(ty)
            })
        });
        if pending == before {
            return Err("recursive by-value model".into());
        }
    }
    for (_, item) in &items {
        if let Item::Impl(i) = item {
            out += &constructor(i, &records)?
        }
    }
    Ok(out)
}
struct Field {
    name: String,
    key: String,
    ty: String,
    skip: bool,
    patch: bool,
    raw: String,
}
fn inner<'a>(raw: &'a str, kind: &str) -> Option<&'a str> {
    raw.strip_prefix(kind)?.strip_prefix('<')?.strip_suffix('>')
}
fn lower(raw: &str, module: &str, origins: &Names, exports: &Names) -> Result<String> {
    let recur = |t| lower(t, module, origins, exports);
    if let Some(t) = inner(raw, "Box") {
        return recur(t);
    }
    for kind in ["Option", "Vec"] {
        if let Some(t) = inner(raw, kind) {
            return Ok(format!("{kind}<{}>", recur(t)?));
        }
    }
    for kind in ["std::collections::BTreeMap", "std::collections::HashMap"] {
        if let Some(t) = inner(raw, kind).and_then(|t| t.strip_prefix("String,")) {
            return Ok(format!("Map<str, {}>", recur(t)?));
        }
    }
    Ok(match raw {
        "String" => "str",
        "bool" | "i32" | "i64" | "f64" => raw,
        "serde_json::Value" => "std.json.Value",
        _ if origins.get(raw).is_some_and(|m| m == module) => raw,
        _ if exports.contains_key(raw) => {
            raw.strip_prefix("models::").ok_or("invalid model type")?
        }
        _ => return Err(format!("unsupported field type {raw}")),
    }
    .into())
}
fn field(f: &syn::Field, module: &str, origins: &Names, exports: &Names) -> Result<Field> {
    if !matches!(f.vis, Visibility::Public(_)) {
        return Err("private field".into());
    }
    let name = f.ident.as_ref().ok_or("unnamed field")?.to_string();
    let mut key = name.clone();
    let (mut skip, mut patch, mut default) = (false, false, false);
    for a in &f.attrs {
        if a.path().is_ident("doc") {
            continue;
        }
        if !a.path().is_ident("serde") {
            return Err("unknown field attribute".into());
        }
        a.parse_nested_meta(|m| {
            if m.path.is_ident("default") {
                default = true;
                return Ok(());
            }
            let val = m.value()?.parse::<syn::LitStr>()?.value();
            match tokens(&m.path).as_str() {
                "rename" => key = val,
                "skip_serializing_if" if val == "Option::is_none" => skip = true,
                "with" if val == "::serde_with::rust::double_option" => patch = true,
                _ => return Err(m.error("unsupported adapter")),
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    }
    let raw = tokens(&f.ty);
    if !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || ((default || skip) && inner(&raw, "Option").is_none())
        || patch != raw.starts_with("Option<Option<")
        || (patch && !(default && skip))
    {
        return Err(format!("unsupported field {name}"));
    }
    let ty = if patch {
        format!(
            "std.FieldPatch<{}>",
            lower(
                inner(inner(&raw, "Option").unwrap(), "Option").unwrap(),
                module,
                origins,
                exports
            )?
        )
    } else {
        lower(&raw, module, origins, exports)?
    };
    Ok(Field {
        name,
        key,
        ty,
        skip,
        patch,
        raw,
    })
}
fn record(
    s: &syn::ItemStruct,
    module: &str,
    origins: &Names,
    exports: &Names,
    out: &mut String,
) -> Result<Vec<Field>> {
    let n = &s.ident;
    let mut derives = BTreeSet::new();
    for a in &s.attrs {
        if a.path().is_ident("doc") {
            continue;
        }
        if !a.path().is_ident("derive") {
            return Err("unsupported record attribute".into());
        }
        a.parse_nested_meta(|m| {
            derives.insert(tokens(&m.path));
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    }
    let default = derives.remove("Default");
    if derives
        != ["Clone", "Debug", "PartialEq", "Serialize", "Deserialize"]
            .map(String::from)
            .into()
    {
        return Err("unexpected model derives".into());
    }
    let fields = s
        .fields
        .iter()
        .map(|f| field(f, module, origins, exports))
        .collect::<Result<Vec<_>>>()?;
    if fields.is_empty()
        || fields.iter().map(|f| &f.key).collect::<BTreeSet<_>>().len() != fields.len()
    {
        return Err("empty record or duplicate JSON key".into());
    }
    let custom = fields
        .iter()
        .any(|f| f.patch || f.raw.contains("BTreeMap<"));
    let mut plain = String::new();
    let mut read = String::new();
    let mut decode = String::new();
    let mut encode = String::new();
    let mut init = String::new();
    for f in &fields {
        let Field { name, key, ty, .. } = f;
        let decl = format!("pub f_{name}: {ty},\n");
        plain += &format!("    {decl}");
        let omit = if f.skip && !f.patch {
            ", omit_empty: true"
        } else {
            ""
        };
        read += &format!("    @std.Json(rename: \"{key}\"{omit}) {decl}");
        decode += &format!("f_{name}: move input.f_{name}, ");
        let val = match ty.as_str() {
            "str" => "\"\"".into(),
            "bool" => "false".into(),
            "i32" | "i64" => "0".into(),
            "f64" => "0.0".into(),
            _ if f.patch => ".Unchanged".into(),
            _ if ty.starts_with("Option<") => ".None".into(),
            _ if ty.starts_with("Vec<") => "[]".into(),
            _ if ty.starts_with("Map<") => ty.replacen("Map<", "Map.new<", 1) + "()",
            _ => format!("{ty}.default()"),
        };
        init += &format!("f_{name}: {val}, ");
        let guard = if f.patch { "is_unchanged" } else { "is_none" };
        if f.skip {
            encode += &format!("        if !x.f_{name}.{guard}() {{\n")
        }
        encode += &format!(
            r#"        if !first {{ std.json.put(mut out, mut at, ",") }}
        first = false
        std.json.put(mut out, mut at, "\"{key}\":")
"#
        );
        if f.raw.starts_with("std::collections::BTreeMap<") {
            encode += &format!("        write_sorted(x.f_{name}, mut out, mut at)\n");
        } else if f.raw.starts_with("Option<std::collections::BTreeMap<") {
            encode += &format!(
                r#"        match x.f_{name} {{
            .Some(m) => write_sorted(m, mut out, mut at),
            .None => std.json.put(mut out, mut at, "null"),
        }}
"#
            );
        } else if f.raw.contains("BTreeMap<") {
            return Err("unsupported sorted map nesting".into());
        } else {
            encode += &format!("        x.f_{name}.to_json(mut out, mut at)\n");
        }
        if f.skip {
            encode += "        }\n"
        }
    }
    if custom {
        *out += &format!(
            r#"@derive(std.Json)
priv struct Read_{n} {{
{read}}}
@derive(std.Eq)
pub struct {n} {{
{plain}}}
impl std.Json for {n} {{
    fn to_json(x: Self, mut out: [u8], mut at: u64) {{
        std.json.put(mut out, mut at, "{{")
        let first = true
{encode}        std.json.put(mut out, mut at, "}}")
    }}
    fn from_json(bytes: [u8], mut at: u64) -> Self fails {{ std.json.Bad }} {{
        {n}.from_json_at(bytes, mut at, 0)?
    }}
    fn from_json_at(bytes: [u8], mut at: u64, depth: u64) -> Self fails {{ std.json.Bad }} {{
        let input = Read_{n}.from_json_at(bytes, mut at, depth)?
        {n} {{ {decode} }}
    }}
    fn absent() -> Self fails {{ std.json.Bad }} {{
        fail std.json.Bad {{ at: 0, expected: "object", found: .Missing }}
    }}
}}
"#
        );
    } else {
        *out += &format!("@derive(std.Json, std.Eq)\npub struct {n} {{\n{read}}}\n")
    }
    if default {
        *out += &format!("pub fn {n}.default() -> {n} {{ {n} {{ {init} }} }}\n")
    }
    Ok(fields)
}
fn constructor(i: &syn::ItemImpl, records: &BTreeMap<String, Vec<Field>>) -> Result<String> {
    let n = tokens(&i.self_ty);
    let fields = records.get(&n).ok_or("unknown constructor owner")?;
    let [syn::ImplItem::Fn(f)] = i.items.as_slice() else {
        return Err("expected a single constructor".into());
    };
    if !i.attrs.is_empty()
        || i.trait_.is_some()
        || !tokens(&i.generics).is_empty()
        || !matches!(f.vis, Visibility::Public(_))
        || f.attrs.iter().any(|a| !a.path().is_ident("doc"))
        || tokens(&f.sig) != format!("fnnew({})->{n}", tokens(&f.sig.inputs))
    {
        return Err(format!("unsupported constructor {n}"));
    }
    let [syn::Stmt::Expr(syn::Expr::Struct(body), None)] = f.block.stmts.as_slice() else {
        return Err("expected record literal".into());
    };
    if tokens(&body.path) != n || body.rest.is_some() || body.fields.len() != fields.len() {
        return Err("constructor shape".into());
    }
    let mut params = Names::new();
    let mut init = String::new();
    for field in fields {
        let name = &field.name;
        let expr = body
            .fields
            .iter()
            .find(|v| tokens(&v.member) == *name)
            .ok_or("missing constructor member")?;
        let val = tokens(&expr.expr);
        let value = if val == "None" && field.raw.starts_with("Option<") {
            if field.patch {
                ".Unchanged".into()
            } else {
                ".None".into()
            }
        } else {
            let raw = if val == format!("Box::new({name})") {
                inner(&field.raw, "Box").ok_or("unexpected Box")?
            } else if val == *name && !field.patch {
                &field.raw
            } else {
                return Err(format!("unexpected constructor expression {val}"));
            };
            params.insert(
                format!("{name}:{raw}"),
                format!("move v_{name}: {}", field.ty),
            );
            format!("move v_{name}")
        };
        init += &format!("f_{name}: {value}, ");
    }
    let mut args = Vec::new();
    for arg in &f.sig.inputs {
        args.push(
            params
                .remove(&tokens(arg))
                .ok_or("unmatched constructor argument")?,
        )
    }
    if !params.is_empty() {
        return Err("missing constructor argument".into());
    }
    Ok(format!(
        "pub fn {n}.new({}) -> {n} {{ {n} {{ {init} }} }}\n",
        args.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Field> {
        let item: syn::ItemStruct = syn::parse_str(&format!("struct S {{ {s} }}")).unwrap();
        field(
            item.fields.iter().next().unwrap(),
            "s",
            &Names::new(),
            &Names::new(),
        )
    }

    #[test]
    fn double_option_requires_the_wire_adapter() {
        let valid = r#"#[serde(default, with="::serde_with::rust::double_option", skip_serializing_if="Option::is_none")] pub x: Option<Option<Vec<String>>>"#;
        let f = parse(valid).unwrap();
        assert_eq!(f.ty, "std.FieldPatch<Vec<str>>");
        assert!(f.skip && f.patch);
        for invalid in [
            valid.replace("default,", ""),
            valid.replace("double_option", "custom"),
            "pub x: Option<Option<String>>".into(),
            "#[serde(flatten)] pub x: String".into(),
            "pub x: std::collections::BTreeMap<i64,String>".into(),
        ] {
            assert!(parse(&invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn rejects_computed_constructors() {
        let fields = BTreeMap::from([("S".into(), vec![parse("pub n: i64").unwrap()])]);
        let good = syn::parse_quote!(impl S { pub fn new(n:i64)->S { S { n } } });
        assert!(
            constructor(&good, &fields)
                .unwrap()
                .contains("f_n: move v_n")
        );
        let bad = syn::parse_quote!(impl S { pub fn new(n:i64)->S { S { n:n+1 } } });
        assert!(constructor(&bad, &fields).is_err());
    }
}
