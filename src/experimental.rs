//! Compile experimental gating without loading the host proc-macro dylib.
use super::context_ids::parse;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeSet, fs, path::Path};
use syn::{Attribute, Item, LitStr, Token, punctuated::Punctuated};

pub const PACKAGE: &str = "codex-experimental-api-macros";
const SOURCE: &str = include_str!("experimental.rs.in");

fn check(text: &str) -> Result<(), String> {
    if parse(text)?.into_token_stream().to_string()
        != parse(SOURCE)?.into_token_stream().to_string()
    {
        return Err("unsupported ExperimentalApi expansion".into());
    }
    Ok(())
}

pub fn translate(path: &Path, ns: &str, deps: &[Value]) -> Result<String, String> {
    let expected = [
        ("proc-macro2", "^1", vec![]),
        ("quote", "^1", vec![]),
        ("syn", "^2", vec!["full", "extra-traits"]),
    ];
    if deps.len() != expected.len()
        || !expected.iter().all(|(name, req, features)| {
            deps.iter().any(|d| {
                d["name"] == *name
                    && d["req"] == *req
                    && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                    && d["features"] == serde_json::json!(features)
                    && d["uses_default_features"] == true
                    && d["optional"] == false
                    && d["target"].is_null()
                    && d["kind"].is_null()
                    && d["rename"].is_null()
            })
        })
    {
        return Err("unsupported ExperimentalApi dependencies".into());
    }
    check(&fs::read_to_string(path).map_err(|e| e.to_string())?)?;
    Ok(format!(
        "namespace {ns}\n{}",
        include_str!("experimental.blood")
    ))
}

fn derived(attrs: &[Attribute]) -> Result<bool, String> {
    for a in attrs.iter().filter(|a| a.path().is_ident("derive")) {
        let paths = a
            .parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
            .map_err(|e| e.to_string())?;
        if paths.iter().any(|p| {
            p.segments
                .last()
                .is_some_and(|s| s.ident == "ExperimentalApi")
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn camel(name: &str) -> String {
    let mut upper = false;
    let mut out = String::new();
    for c in name.chars() {
        if c == '_' {
            upper = true;
            continue;
        }
        out.push(if upper { c.to_ascii_uppercase() } else { c });
        upper = false;
    }
    out
}

type Entry = (String, String, String);
fn collect(src: &str, entries: &mut BTreeSet<Entry>) -> Result<(), String> {
    for item in parse(src)?.items {
        let s = match item {
            Item::Struct(s) if derived(&s.attrs)? => s,
            Item::Union(u) if derived(&u.attrs)? => {
                return Err("ExperimentalApi does not support unions".into());
            }
            _ => continue,
        };
        for (i, field) in s.fields.iter().enumerate() {
            let Some(reason) = field
                .attrs
                .iter()
                .filter(|a| a.path().is_ident("experimental"))
                .find_map(|a| a.parse_args::<LitStr>().ok())
            else {
                continue;
            };
            let key = field
                .ident
                .as_ref()
                .map(|n| camel(&n.to_string()))
                .unwrap_or_else(|| i.to_string());
            if !entries.insert((s.ident.to_string(), key, reason.value())) {
                return Err(format!("duplicate experimental field on {}", s.ident));
            }
        }
    }
    Ok(())
}

// Blood has no linker-time inventory. Collect active declaration files at build time.
pub fn inventory(ns: &str, macros: &str, paths: &[String]) -> Result<String, String> {
    let mut entries = BTreeSet::new();
    for path in paths {
        let src = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        collect(&src, &mut entries)?;
    }
    let mut out = format!(
        "namespace {ns}\n\npub fn experimental_fields() -> Vec<{macros}.ExperimentalField> {{\n    [\n"
    );
    for (ty, key, reason) in entries {
        let args = [ty, key, reason]
            .map(|s| format!("{:?}", s.replace('$', "$$")))
            .join(", ");
        out += &format!("        {macros}.registration({args}),\n");
    }
    out += "    ]\n}\n";
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expansion_drift_is_rejected() {
        check(SOURCE).unwrap();
        for (before, after) in [
            ("is_some()", "is_none()"),
            ("to_ascii_uppercase", "to_ascii_lowercase"),
            ("inventory::submit", "inventory::ignore"),
            ("nested", "skip"),
        ] {
            assert!(check(&SOURCE.replace(before, after)).is_err());
        }
    }
    #[test]
    fn inventory_tracks_field_not_enum_or_nested_reasons() {
        let mut rows = BTreeSet::new();
        collect(r#"
            #[derive(ExperimentalApi)] struct C { #[experimental(nested)] x:A, #[experimental("on")] some__flag:bool }
            #[derive(m::ExperimentalApi)] struct A(u32,#[experimental("item")] Option<bool>);
            #[derive(ExperimentalApi)] enum E { #[experimental("variant")] V }
            struct Ignored { #[experimental("ignored")] x:bool }
        "#,&mut rows).unwrap();
        assert_eq!(
            rows,
            BTreeSet::from([
                ("C".into(), "someFlag".into(), "on".into()),
                ("A".into(), "1".into(), "item".into())
            ])
        );
        assert!(collect("#[derive(ExperimentalApi)] union U { x:u8 }", &mut rows).is_err());
    }
}
