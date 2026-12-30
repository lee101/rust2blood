//! Standalone Serde records. Unknown representation changes reject a record.
use std::collections::{BTreeMap, BTreeSet};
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
    tag: Option<String>,
    other: bool,
    skip_if: Option<String>,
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
                } else if m.path.is_ident("skip_serializing_if") && a.skip_if.is_none() {
                    a.skip_if = Some(m.value()?.parse::<syn::LitStr>()?.value())
                } else if m.path.is_ident("other") && !a.other {
                    a.other = true;
                } else if m.path.is_ident("tag") && a.tag.is_none() {
                    a.tag = Some(m.value()?.parse::<syn::LitStr>()?.value())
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
#[derive(Clone, Copy, Default)]
struct Mode {
    decode_only: bool,
    std_map: bool,
}
// Resolve explicit file-level imports before generating both the Blood type
// and the isolated Rust oracle. A bare Value might come from TOML or elsewhere.
pub fn qualify_json_values(file: &mut syn::File) {
    use syn::visit_mut::VisitMut;
    struct Qualify(BTreeSet<String>);
    impl VisitMut for Qualify {
        fn visit_type_mut(&mut self, ty: &mut Type) {
            if let Type::Path(p) = ty
                && p.qself.is_none()
                && let Some(id) = p.path.get_ident()
                && self.0.contains(&id.to_string())
            {
                *ty = syn::parse_quote!(serde_json::Value);
            } else {
                syn::visit_mut::visit_type_mut(self, ty);
            }
        }
    }
    let mut names = BTreeSet::new();
    for item in &file.items {
        let Item::Use(u) = item else { continue };
        if attrs(&u.attrs).is_none() {
            continue;
        }
        let syn::UseTree::Path(path) = &u.tree else {
            continue;
        };
        if path.ident != "serde_json" {
            continue;
        }
        match &*path.tree {
            syn::UseTree::Name(n) if n.ident == "Value" => {
                names.insert(n.ident.to_string());
            }
            syn::UseTree::Rename(n) if n.ident == "Value" => {
                names.insert(n.rename.to_string());
            }
            _ => {}
        }
    }
    if names.is_empty() {
        return;
    }
    let mut visitor = Qualify(names);
    for item in &mut file.items {
        match item {
            Item::Struct(s) if s.generics.params.is_empty() => {
                visitor.visit_fields_mut(&mut s.fields)
            }
            Item::Enum(e) if e.generics.params.is_empty() => {
                for v in &mut e.variants {
                    visitor.visit_fields_mut(&mut v.fields);
                }
            }
            _ => {}
        }
    }
}

fn json_value(p: &syn::TypePath) -> bool {
    p.qself.is_none()
        && p.path.segments.len() == 2
        && p.path.segments[0].ident == "serde_json"
        && p.path.segments[1].ident == "Value"
        && p.path.segments.iter().all(|s| s.arguments.is_empty())
}

fn ty(t: &Type, local: &BTreeSet<String>, mode: Mode) -> Option<String> {
    let Type::Path(p) = t else { return None };
    if json_value(p) {
        return Some("std.json.Value".into());
    }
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
            _ if local.contains(&n) => Some(n),
            _ => None,
        },
        PathArguments::AngleBracketed(a) if mode.std_map && n == "HashMap" && a.args.len() == 2 => {
            let (GenericArgument::Type(Type::Path(k)), GenericArgument::Type(v)) =
                (&a.args[0], &a.args[1])
            else {
                return None;
            };
            if k.qself.is_some() || !k.path.is_ident("String") {
                return None;
            }
            Some(format!("Map<str, {}>", ty(v, local, mode)?))
        }
        PathArguments::AngleBracketed(a)
            if a.args.len() == 1 && matches!(n.as_str(), "Option" | "Vec") =>
        {
            let GenericArgument::Type(t) = &a.args[0] else {
                return None;
            };
            Some(format!("{n}<{}>", ty(t, local, mode)?))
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
    lower(item, &BTreeSet::new(), Mode::default())
}
fn field_code(
    f: &syn::Field,
    case: Option<&str>,
    tag: Option<&str>,
    local: &BTreeSet<String>,
    mode: Mode,
    visibility: &str,
) -> Option<String> {
    let label = f.ident.as_ref()?.unraw().to_string();
    let field = attrs(&f.attrs)?;
    if field.other || field.tag.is_some() || field.case.is_some() || field.deny || field.transparent
    {
        return None;
    }
    let wire = field.rename.unwrap_or(rename(&label, case, false)?);
    if Some(wire.as_str()) == tag || tag.is_some() && field.alias.as_deref() == tag {
        return None;
    }
    let mut opts = vec![format!("rename: {}", key(&wire)?)];
    if let Some(alias) = field.alias {
        opts.push(format!("alias: {}", key(&alias)?))
    }
    let ty = ty(&f.ty, local, mode)?;
    if let Some(predicate) = field.skip_if.filter(|_| !mode.decode_only) {
        match predicate.as_str() {
            "Option::is_none" if ty.starts_with("Option<") => {}
            "Vec::is_empty" if field.default && ty.starts_with("Vec<") => {}
            "String::is_empty" if field.default && ty == "str" => {}
            _ => return None,
        }
        opts.push("omit_empty: true".into());
    } else if field.default && !ty.starts_with("Option<") {
        if local.contains(&ty) {
            return None;
        }
        opts.push("default: true".into())
    }
    Some(format!(
        "@std.Json({}) {visibility}f_{label}: {ty}",
        opts.join(", ")
    ))
}
fn lower(item: &Item, local: &BTreeSet<String>, mode: Mode) -> Option<(String, String)> {
    let (id, list) = match item {
        Item::Struct(s) if s.generics.params.is_empty() => (&s.ident, &s.attrs),
        Item::Enum(e) if e.generics.params.is_empty() => (&e.ident, &e.attrs),
        _ => return None,
    };
    let a = attrs(list)?;
    if a.other
        || !a.serialize
        || !a.deserialize
        || a.default
        || a.alias.is_some()
        || a.skip_if.is_some()
    {
        return None;
    }
    let name = id.unraw().to_string();
    let mut out = String::from("@derive(std.Json)\n");
    if let Some(tag) = &a.tag {
        if !matches!(item, Item::Enum(_)) {
            return None;
        }
        out += &format!("@std.Json(tag: {})\n", key(tag)?);
    }
    match item {
        Item::Struct(s) if a.transparent && s.fields.len() == 1 && !a.deny && a.case.is_none() => {
            let f = s.fields.iter().next()?;
            if f.attrs.iter().any(|v| !v.path().is_ident("doc")) {
                return None;
            }
            let t = ty(&f.ty, local, mode)?;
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
                let field = field_code(f, a.case.as_deref(), None, local, mode, "pub ")?;
                out.push_str(&format!("    {field}\n"));
            }
            out.push_str("}\n");
        }
        Item::Enum(e) if !a.transparent && !a.deny && !e.variants.is_empty() => {
            out.push_str(&format!("pub enum {name} {{\n"));
            let mut variants = vec![];
            let mut fallback = None;
            for (i, v) in e.variants.iter().enumerate() {
                if matches!(v.fields, Fields::Unnamed(_)) || v.discriminant.is_some() {
                    return None;
                }
                let field = attrs(&v.attrs)?;
                if field.tag.is_some()
                    || field.skip_if.is_some()
                    || field.alias.is_some()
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
                if field.other {
                    if i + 1 != e.variants.len()
                        || a.tag.is_some()
                        || e.variants.iter().any(|v| !matches!(v.fields, Fields::Unit))
                    {
                        return None;
                    }
                    fallback = Some(label.clone());
                }
                variants.push((label.clone(), key(&wire)?));
                let payload = match &v.fields {
                    Fields::Unit => String::new(),
                    Fields::Named(fields) if fields.named.is_empty() && a.tag.is_some() => {
                        String::new()
                    }
                    Fields::Named(fields) if !fields.named.is_empty() => {
                        let args = fields
                            .named
                            .iter()
                            .map(|f| {
                                field_code(
                                    f,
                                    field.case.as_deref(),
                                    a.tag.as_deref(),
                                    local,
                                    mode,
                                    "",
                                )
                            })
                            .collect::<Option<Vec<_>>>()?;
                        format!(" {{ {} }}", args.join(", "))
                    }
                    _ => return None,
                };
                out += &format!(
                    "    @std.Json(rename: {}) V{label}{payload},\n",
                    key(&wire)?
                );
            }
            if let Some(other) = fallback {
                return Some((name.clone(), other_enum(&name, &variants, &other)));
            }
            out.push_str("}\n");
        }
        _ => return None,
    }
    Some((name, out))
}

// Emit only the data declaration, original serde attributes and generated scalar
// inputs. Omit application code, custom derives and unrelated attribute macros.
fn sample(t: &Type, present: bool, local: &BTreeMap<String, usize>) -> String {
    let Type::Path(p) = t else { unreachable!() };
    if json_value(p) {
        return if present {
            r#"serde_json::json!({"a":[true,17,null,"猫"],"z":{"nested":false}})"#.into()
        } else {
            "serde_json::Value::Null".into()
        };
    }
    let seg = &p.path.segments[0];
    match seg.ident.to_string().as_str() {
        "String" if !present => "String::new()".into(),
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
                (true, true) => format!("vec![{}]", sample(inner, true, local)),
                (true, false) => "vec![]".into(),
                (false, true) => format!("Some({})", sample(inner, true, local)),
                (false, false) => "None".into(),
            }
        }
        name if local.contains_key(name) => format!("make_{}({present})", local[name]),
        _ => {
            if present {
                "17".into()
            } else {
                "0".into()
            }
        }
    }
}
fn fixture(item: &Item, local: &BTreeMap<String, usize>) -> (String, String, Vec<String>) {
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
                        let val = sample(&f.ty, present, local);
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
            let mut values = vec![];
            for v in &mut e.variants {
                v.attrs.retain(keep);
                for f in &mut v.fields {
                    f.attrs.retain(keep);
                }
                let path = format!("{}::{}", e.ident, v.ident);
                if matches!(v.fields, Fields::Unit) {
                    values.push(path);
                    continue;
                }
                for present in [true, false] {
                    let args = v
                        .fields
                        .iter()
                        .map(|f| {
                            format!(
                                "{}: {}",
                                f.ident.as_ref().unwrap(),
                                sample(&f.ty, present, local)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    values.push(format!("{path} {{ {args} }}"));
                }
            }
            (e.ident.unraw().to_string(), values)
        }
        _ => unreachable!(),
    };
    (
        name,
        format!(
            "#[derive(serde::Serialize,serde::Deserialize)] {}",
            record.to_token_stream()
        ),
        expressions,
    )
}

pub struct Schema<'a> {
    pub name: String,
    pub code: String,
    root_start: usize,
    items: Vec<&'a Item>,
}
impl Schema<'_> {
    /// Only the root declaration; a module emits its local dependencies once.
    pub fn root_code(&self) -> &str {
        &self.code[self.root_start..]
    }

    pub fn probe_all(&self, file: &syn::File, ns: &str) -> Result<String, String> {
        let mut src = PRELUDE.to_string();
        let mut main = String::from("fn main(){\n");
        for (i, item) in self.items.iter().enumerate() {
            let dep = schema(file, item).ok_or("unsupported dependency probe")?;
            src += &dep.probe(ns, i);
            main += &format!("r{i}::probe();\n");
        }
        Ok(src + &main + "}\n")
    }

    pub fn probe(&self, ns: &str, id: usize) -> String {
        let mut src = format!("mod r{id} {{\n");
        let mut local = BTreeMap::new();
        for (i, item) in self.items.iter().enumerate() {
            let (name, decl, values) = fixture(item, &local);
            src += &decl;
            if name == self.name {
                src += " pub fn probe() {\n";
                for value in values {
                    src += &format!("super::check({ns:?},{name:?}, {value});\n");
                }
                src += "}\n";
            } else {
                src += &format!(
                    " fn make_{i}(present:bool)->{name}{{ if present {{ {} }} else {{ {} }} }}\n",
                    values[0],
                    values.last().unwrap()
                );
                local.insert(name, i);
            }
        }
        src += "}\n";
        src
    }
}

fn type_id(item: &Item) -> Option<String> {
    match item {
        Item::Struct(s) => Some(s.ident.unraw().to_string()),
        Item::Enum(e) => Some(e.ident.unraw().to_string()),
        _ => None,
    }
}

// Follow only bare local types and the two supported containers. Unsupported
// types, ambiguous cfg declarations and cycles reject the complete root.
pub fn schema<'a>(file: &'a syn::File, root: &'a Item) -> Option<Schema<'a>> {
    build_schema(file, root, Mode::default())
}

pub fn decoder(file: &syn::File, name: &str) -> Result<String, String> {
    inbound(file, name, None)
}
pub fn inbound(
    file: &syn::File,
    name: &str,
    derives: Option<&crate::derives::Derives>,
) -> Result<String, String> {
    use quote::ToTokens;
    let mut matches = file
        .items
        .iter()
        .filter(|i| type_id(i).as_deref() == Some(name));
    let root = matches.next().ok_or("missing decoder root")?;
    if matches.next().is_some() {
        return Err("ambiguous decoder root".into());
    }
    let std_map=file.items.iter().any(|i|matches!(i,Item::Use(u) if u.to_token_stream().to_string()==quote::quote!(use std::collections::HashMap;).to_string()));
    let mode = Mode {
        decode_only: true,
        std_map,
    };
    let mut schema = build_schema(file, root, mode).ok_or("unsupported decoder schema")?;
    if let Some(d) = derives {
        let mut code = String::new();
        let mut local = BTreeSet::new();
        for item in schema.items {
            let (id, decl) = lower(item, &local, mode).ok_or("invalid decoder declaration")?;
            let traits = d.annotations(item)?;
            code += &decl.replacen("@derive(", &format!("@derive({traits}"), 1);
            local.insert(id);
        }
        schema.code = code;
    }
    Ok(format!(
        "// Inbound only. Serialization predicates are excluded.\n{}",
        schema.code
    ))
}
fn build_schema<'a>(file: &'a syn::File, root: &'a Item, mode: Mode) -> Option<Schema<'a>> {
    let name = type_id(root)?;
    if let Some((_, code)) = declaration(root) {
        return Some(Schema {
            name,
            code,
            root_start: 0,
            items: vec![root],
        });
    }
    fn visit<'a>(
        file: &'a syn::File,
        item: &'a Item,
        visiting: &mut BTreeSet<String>,
        local: &mut BTreeSet<String>,
        schema: &mut Schema<'a>,
        mode: Mode,
    ) -> Option<()> {
        let name = type_id(item)?;
        if local.contains(&name) {
            return Some(());
        }
        if !visiting.insert(name.clone()) || visiting.len() > 64 {
            return None;
        }
        let fields = match item {
            Item::Struct(s) => s.fields.iter().collect::<Vec<_>>(),
            Item::Enum(e) => e
                .variants
                .iter()
                .flat_map(|v| v.fields.iter())
                .collect::<Vec<_>>(),
            _ => return None,
        };
        for f in fields {
            if ty(&f.ty, local, mode).is_some() {
                continue;
            }
            let mut t = &f.ty;
            loop {
                let Type::Path(p) = t else { return None };
                if p.qself.is_some() || p.path.leading_colon.is_some() || p.path.segments.len() != 1
                {
                    return None;
                }
                let seg = &p.path.segments[0];
                if let PathArguments::AngleBracketed(a) = &seg.arguments
                    && (seg.ident == "Option" || seg.ident == "Vec")
                    && a.args.len() == 1
                    && let GenericArgument::Type(inner) = &a.args[0]
                {
                    t = inner;
                    continue;
                }
                if !seg.arguments.is_empty() {
                    return None;
                }
                let id = seg.ident.to_string();
                let mut matches = file
                    .items
                    .iter()
                    .filter(|v| type_id(v).as_deref() == Some(id.as_str()));
                let dep = matches.next()?;
                if matches.next().is_some() {
                    return None;
                }
                visit(file, dep, visiting, local, schema, mode)?;
                break;
            }
        }
        let (_, decl) = lower(item, local, mode)?;
        schema.root_start = schema.code.len();
        schema.code += &decl;
        schema.items.push(item);
        visiting.remove(&name);
        local.insert(name);
        Some(())
    }
    let mut result = Schema {
        name,
        code: String::new(),
        root_start: 0,
        items: vec![],
    };
    visit(
        file,
        root,
        &mut BTreeSet::new(),
        &mut BTreeSet::new(),
        &mut result,
        mode,
    )?;
    Some(result)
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

#[test]
fn json_values_require_the_serde_json_import() {
    for (import, accepted) in [
        ("use serde_json::Value as Data;", true),
        ("use toml::Value as Data;", false),
        (
            "#[cfg(feature=\"json\")] use serde_json::Value as Data;",
            false,
        ),
        ("", false),
    ] {
        let mut file = syn::parse_file(&format!(
            "{import} #[derive(Serialize, Deserialize)] struct Record {{ data: Option<Vec<Data>> }}"
        ))
        .unwrap();
        qualify_json_values(&mut file);
        let result = schema(&file, file.items.last().unwrap());
        assert_eq!(result.is_some(), accepted);
        if let Some(s) = result {
            assert!(s.code.contains("Option<Vec<std.json.Value>>"));
            assert!(s.probe("test", 0).contains("serde_json::json!"));
        }
    }
}

#[test]
fn nested_schema_checks_the_whole_closure() {
    let derive = "#[derive(Serialize,Deserialize)]";
    for (dep, ok) in [
        ("enum Leaf{One,Two}", true),
        ("struct Leaf{unknown:Remote}", false),
        ("struct Leaf{back:Vec<Root>}", false),
        ("enum Leaf{A} struct Leaf{}", false),
    ] {
        let file = syn::parse_file(&format!(
            "{derive} struct Root{{a:Vec<Option<Leaf>>, b:Leaf}} {derive} {dep}"
        ))
        .unwrap();
        let result = schema(&file, &file.items[0]);
        assert_eq!(result.is_some(), ok);
        if let Some(s) = result {
            assert_eq!(s.code.matches("pub enum Leaf").count(), 1);
            assert!(s.root_code().contains("pub struct Root"));
            assert!(!s.root_code().contains("pub enum Leaf"));
            let leaf = schema(&file, &file.items[1]).unwrap();
            assert_eq!(leaf.root_code(), leaf.code);
            assert_eq!(format!("{}{}", leaf.root_code(), s.root_code()), s.code);
            assert!(s.probe("demo", 0).contains("make_0(true)"));
        }
    }
}

#[test]
fn omission_requires_equivalent_missing_field_behavior() {
    for (attrs, ty, ok) in [
        (
            r#"skip_serializing_if="Vec::is_empty""#,
            "Vec<String>",
            false,
        ),
        (
            r#"default,skip_serializing_if="Vec::is_empty""#,
            "Vec<String>",
            true,
        ),
        (
            r#"skip_serializing_if="Option::is_none""#,
            "Option<bool>",
            true,
        ),
        (r#"skip_serializing_if="custom""#, "String", false),
    ] {
        let item = syn::parse_str(&format!(
            "#[derive(Serialize,Deserialize)] struct Record{{#[serde({attrs})] f:{ty}}}"
        ))
        .unwrap();
        assert_eq!(declaration(&item).is_some(), ok);
    }
}

#[test]
fn decoder_only_ignores_encoding_predicates() {
    let file = syn::parse_file(
        r#"
        use std::collections::HashMap;
        #[derive(Serialize,Deserialize)] struct Params{caps:Option<Caps>}
        #[derive(Serialize,Deserialize)] struct Caps{
           #[serde(default,skip_serializing_if="std::ops::Not::not")] enabled:bool,
           extra:Option<HashMap<String,serde_json::Value>>
        }
    "#,
    )
    .unwrap();
    let code = decoder(&file, "Params").unwrap();
    assert!(code.contains("Option<Map<str, std.json.Value>>") && code.contains("default: true"));
    assert!(schema(&file, &file.items[1]).is_none());
}

#[test]
fn tagged_records_preserve_field_names_and_reject_collisions() {
    let parse = |fields: &str| {
        syn::parse_file(&format!(r#"#[derive(Serialize,Deserialize)] #[serde(tag="type",rename_all="snake_case")] enum Event{{Idle,ValueSet{{{fields}}}}}"#)).unwrap()
    };
    let file = parse("data:Option<String>");
    let s = schema(&file, &file.items[0]).unwrap();
    assert!(s.code.contains(r#"@std.Json(tag: "type")"#) && s.code.contains("value_set"));
    assert!(
        s.probe("demo", 0)
            .contains("Event::ValueSet { data: None }")
    );
    for bad in [
        r#"#[serde(rename="type")] data:bool"#,
        r#"#[serde(alias="type")] data:bool"#,
        "data:Unknown",
    ] {
        assert!(declaration(&parse(bad).items[0]).is_none())
    }
}

// Decode string-only #[serde(other)] enums through a transparent JSON string
// so unknown names fall back but wrong JSON types still fail.
fn other_enum(name: &str, variants: &[(String, String)], other: &str) -> String {
    let mut defs = String::new();
    let mut encode = String::new();
    let mut decode = String::new();
    for (v, wire) in variants {
        defs += &format!("    V{v},\n");
        encode += &format!("            .V{v} => {wire},\n");
        if v != other {
            decode += &format!("            {wire} => .V{v},\n")
        }
    }
    format!(
        r#"pub enum {name} {{
{defs}}}
@derive(std.Json)
@std.Json(transparent)
priv struct WireKey_{name} {{ value: str }}
impl std.Json for {name} {{
    fn to_json(x: Self, mut out: [u8], mut at: u64) {{
        let text = match x {{
{encode}        }}
        text.to_json(mut out, mut at)
    }}
    fn from_json(bytes: [u8], mut at: u64) -> Self fails {{ std.json.Bad }} {{
        {name}.from_json_at(bytes, mut at, 0)?
    }}
    fn from_json_at(bytes: [u8], mut at: u64, depth: u64) -> Self fails {{ std.json.Bad }} {{
        let key = WireKey_{name}.from_json_at(bytes, mut at, depth)?
        match key.value {{
{decode}            _ => .V{other},
        }}
    }}
    fn absent() -> Self fails {{ std.json.Bad }} {{
        fail std.json.Bad {{ at: 0, expected: "string", found: .Missing }}
    }}
}}
"#
    )
}

pub fn import(file: &mut syn::File, path: &str, source: &syn::File) -> Result<(), String> {
    use quote::ToTokens;
    let path = syn::parse_str::<syn::Path>(path).map_err(|e| e.to_string())?;
    let expected = quote::quote!(use #path;).to_string();
    if source.attrs.iter().any(|a| !a.path().is_ident("doc"))
        || !file
            .items
            .iter()
            .any(|i| matches!(i,Item::Use(u) if u.to_token_stream().to_string()==expected))
    {
        return Err("expected an unconditional type import".into());
    }
    let id = path
        .segments
        .last()
        .ok_or("missing type")?
        .ident
        .to_string();
    let mut items = source
        .items
        .iter()
        .filter(|i| type_id(i).as_deref() == Some(&id));
    let item = items.next().ok_or("missing external type")?;
    if items.next().is_some()
        || file
            .items
            .iter()
            .any(|i| type_id(i).as_deref() == Some(&id))
        || declaration(item).is_none()
        || !matches!(item,Item::Enum(e) if matches!(e.vis,syn::Visibility::Public(_)))
            && !matches!(item,Item::Struct(s) if matches!(s.vis,syn::Visibility::Public(_)))
    {
        return Err("ambiguous, private or unsupported external type".into());
    }
    file.items.push(item.clone());
    Ok(())
}

#[test]
fn imported_fallback_enum_requires_exact_use() {
    let mut root = syn::parse_file("use dep::Plan;").unwrap();
    let src = syn::parse_file(
        "#[derive(Serialize,Deserialize)] pub enum Plan { A, #[serde(other)] Other }",
    )
    .unwrap();
    assert!(import(&mut root, "wrong::Plan", &src).is_err());
    import(&mut root, "dep::Plan", &src).unwrap();
    assert!(import(&mut root, "dep::Plan", &src).is_err());
    assert!(
        declaration(&root.items[1])
            .unwrap()
            .1
            .contains("_ => .VOther")
    );
}

pub fn unit_names(e: &syn::ItemEnum) -> Option<Vec<String>> {
    let a = attrs(&e.attrs)?;
    e.variants
        .iter()
        .map(|v| rename(&v.ident.to_string(), a.case.as_deref(), true))
        .collect()
}

pub fn module_record(
    s: &syn::ItemStruct,
    local: &BTreeSet<String>,
    default: bool,
) -> Option<String> {
    let mut s = s.clone();
    let a = attrs(&s.attrs)?;
    if a.default != default {
        return None;
    }
    if default {
        if !a.deny || a.case.is_some() || a.rename.is_some() || a.transparent || a.tag.is_some() {
            return None;
        }
        s.attrs.retain(|a| !a.path().is_ident("serde"));
        s.attrs
            .push(syn::parse_quote!(#[serde(deny_unknown_fields)]));
    }
    for f in &mut s.fields {
        let field = attrs(&f.attrs)?;
        if !f
            .attrs
            .iter()
            .all(|a| a.path().is_ident("doc") || a.path().is_ident("serde"))
        {
            return None;
        }
        if default {
            if field.rename.is_some() || field.alias.is_some() {
                return None;
            }
            if matches!(&f.ty,Type::Path(p) if p.path.segments[0].ident=="Vec") {
                f.attrs.push(syn::parse_quote!(#[serde(default)]))
            }
        }
    }
    let mut output = s.clone();
    let mut encode = vec![];
    let mut decode = vec![];
    let mut fields = vec![];
    let mut separate = false;
    let name = s.ident.to_string();
    for (read, write) in s.fields.iter_mut().zip(&mut output.fields) {
        let field = attrs(&read.attrs)?;
        let key = format!("f_{}", read.ident.as_ref()?);
        let kind = ty(&read.ty, local, Mode::default())?;
        fields.push(format!("pub {key}: {kind}"));
        decode.push(format!("{key}: move input.{key}"));
        if field.skip_if.as_deref() == Some("std::ops::Not::not") {
            if !field.default
                || kind != "bool"
                || read
                    .attrs
                    .iter()
                    .filter(|a| !a.path().is_ident("doc"))
                    .count()
                    != 1
            {
                return None;
            }
            separate = true;
            read.attrs = vec![syn::parse_quote!(#[serde(default)])];
            write.ty = syn::parse_quote!(Option<bool>);
            write.attrs = vec![syn::parse_quote!(#[serde(skip_serializing_if="Option::is_none")])];
            encode.push(format!(
                "{key}: if x.{key} {{ .Some(true) }} else {{ .None }}"
            ));
        } else {
            encode.push(format!("{key}: x.{key}.clone()"));
        }
    }
    if separate {
        s.ident = quote::format_ident!("Read_{name}");
        output.ident = quote::format_ident!("Write_{name}");
        let private = |s| {
            lower(&Item::Struct(s), local, Mode::default())
                .map(|(_, d)| d.replace("pub struct", "priv struct"))
        };
        let (read, write) = (private(s)?, private(output)?);
        let fields = fields.join(", ");
        let encode = encode.join(", ");
        let decode = decode.join(", ");
        return Some(format!(
            r#"{read}{write}
@derive(std.Eq)
pub struct {name} {{ {fields} }}
impl std.Json for {name} {{
    fn to_json(x: Self, mut out: [u8], mut at: u64) {{
        let value = Write_{name} {{ {encode} }}
        value.to_json(mut out, mut at)
    }}
    fn from_json(bytes: [u8], mut at: u64) -> Self fails {{ std.json.Bad }} {{
        {name}.from_json_at(bytes, mut at, 0)?
    }}
    fn from_json_at(bytes: [u8], mut at: u64, depth: u64) -> Self fails {{ std.json.Bad }} {{
        let input = Read_{name}.from_json_at(bytes, mut at, depth)?
        {name} {{ {decode} }}
    }}
    fn absent() -> Self fails {{ std.json.Bad }} {{
        fail std.json.Bad {{ at: 0, expected: "object", found: .Missing }}
    }}
}}
"#
        ));
    }
    let (_, decl) = lower(&Item::Struct(s), local, Mode::default())?;
    Some(decl.replacen("@derive(std.Json)", "@derive(std.Eq, std.Json)", 1))
}
