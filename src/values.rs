//! Lower recursive conversions between serde_json and toml value trees.
//! Bind local names in patterns, preserving the order of number fallbacks.
use proc_macro2::{TokenStream, TokenTree};
use quote::{ToTokens, quote};
use std::collections::{BTreeMap, BTreeSet};
use syn::{Expr, Item, Stmt};

fn fits(pattern: TokenStream, actual: TokenStream, names: &mut BTreeMap<String, String>) -> bool {
    let mut actual = actual.into_iter();
    for t in pattern {
        match (t, actual.next()) {
            (TokenTree::Group(a), Some(TokenTree::Group(b))) if a.delimiter() == b.delimiter() => {
                if !fits(a.stream(), b.stream(), names) {
                    return false;
                }
            }
            (TokenTree::Ident(a), Some(TokenTree::Ident(b))) if a.to_string().starts_with("__") => {
                let k = a.to_string();
                if let Some(name) = names.get(&k) {
                    if name != &b.to_string() {
                        return false;
                    }
                } else if names.values().any(|v| v == &b.to_string()) {
                    return false;
                } else {
                    names.insert(k, b.to_string());
                }
            }
            (a, Some(b)) if a.to_string() == b.to_string() => {}
            _ => return false,
        }
    }
    actual.next().is_none()
}

pub fn translate(file: &syn::File, ns: &str) -> Result<String, String> {
    let mut imports = BTreeSet::new();
    let mut fun = None;
    if !file.attrs.is_empty() {
        return Err("unsupported file attributes".into());
    }
    for item in &file.items {
        match item {
            Item::Use(u) if imports.insert(u.to_token_stream().to_string()) => {}
            Item::Fn(f)
                if fun.is_none()
                    && matches!(f.vis, syn::Visibility::Public(_))
                    && f.attrs.iter().all(|a| a.path().is_ident("doc")) =>
            {
                fun = Some(f)
            }
            _ => return Err("unsupported conversion module item".into()),
        }
    }
    if imports
        != BTreeSet::from([
            quote!(
                use serde_json::Value as JsonValue;
            )
            .to_string(),
            quote!(
                use toml::Value as TomlValue;
            )
            .to_string(),
        ])
    {
        return Err("unexpected value imports".into());
    }
    let f = fun.ok_or("missing conversion")?;
    let mut names = BTreeMap::new();
    if !fits(
        quote!(fn __convert(__input:JsonValue)->TomlValue),
        f.sig.to_token_stream(),
        &mut names,
    ) {
        return Err("unsupported value signature".into());
    }
    let name = &names["__convert"];
    let [Stmt::Expr(Expr::Match(m), None)] = f.block.stmts.as_slice() else {
        return Err("expected a value match".into());
    };
    if !super::ident(name)
        || !m.attrs.is_empty()
        || m.expr.to_token_stream().to_string() != names["__input"]
    {
        return Err("expected match on input".into());
    }
    let rules = [
        (
            quote!(JsonValue::Null=>TomlValue::String(String::new())),
            r#".Null => .String("")"#,
        ),
        (
            quote!(JsonValue::String(__s)=>TomlValue::String(__s)),
            ".Str { value: s } => .String(s.clone())",
        ),
        (
            quote!(JsonValue::Bool(__b)=>TomlValue::Boolean(__b)),
            ".Bool { value: b } => .Boolean(b)",
        ),
        (
            quote!(JsonValue::Number(__n)=>{if let Some(__i)=__n.as_i64(){TomlValue::Integer(__i)}else if let Some(__f)=__n.as_f64(){TomlValue::Float(__f)}else{TomlValue::String(__n.to_string())}}),
            r#".Number { value: n } => {
            if n.text == "-0" { return .Float(-0.0) }
            if v.as_i64() is .Some(i) { return .Integer(i) }
            if v.as_f64() is .Some(f) { return .Float(f) }
            .String(n.text.clone())
        }"#,
        ),
        (
            quote!(JsonValue::Array(__a)=>TomlValue::Array(__a.into_iter().map(__convert).collect())),
            r#".List { items: items } => {
            let result = Vec.new<TomlValue>()
            for j in 0..items.len() { result.push(@call(items[j])) }
            .Array(move result)
        }"#,
        ),
        (
            quote!(JsonValue::Object(__map)=>{let __table=__map.into_iter().map(|(__k,__val)|(__k,__convert(__val))).collect::<toml::value::Table>(); TomlValue::Table(__table)}),
            r#".Object { keys: keys, values: values } => {
            let result = Map.new<str, TomlValue>()
            for j in 0..keys.len() { result.insert(keys[j].clone(), @call(values[j])) }
            .Table(move result)
        }"#,
        ),
    ];
    let mut arms = BTreeMap::new();
    for arm in &m.arms {
        let mut a = arm.clone();
        a.comma = None;
        let (i, (_, code)) = rules
            .iter()
            .enumerate()
            .find(|(_, (p, _))| {
                fits(
                    p.clone(),
                    a.to_token_stream(),
                    &mut BTreeMap::from([("__convert".into(), name.clone())]),
                )
            })
            .ok_or("unsupported value arm")?;
        if arms.insert(i, code.replace("@call", name)).is_some() {
            return Err("duplicate arm".into());
        }
    }
    if arms.len() != rules.len() {
        return Err("incomplete conversion".into());
    }
    Ok(format!(
        "namespace {ns}\n\npub enum TomlValue {{ String(str), Integer(i64), Float(f64), Boolean(bool), Array(Vec<TomlValue>), Table(Map<str, TomlValue>) }}\n\npub fn {name}(v: std.json.Value) -> TomlValue {{\n    match v {{\n        {},\n    }}\n}}\n",
        arms.into_values().collect::<Vec<_>>().join(",\n        ")
    ))
}
#[test]
fn recursive_calls_must_preserve_bindings() {
    let pattern = quote!(|(__a, __b)| (__a, convert(__b)));
    for (value, expected) in [
        (quote!(|(x, y)| (x, convert(y))), true),
        (quote!(|(x, y)| (y, convert(x))), false),
        (quote!(|(x, y)| (x, other(y))), false),
    ] {
        assert_eq!(fits(pattern.clone(), value, &mut BTreeMap::new()), expected);
    }
}
