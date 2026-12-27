//! Transparent string_cache::DefaultAtom newtypes. Require plain-string
//! delegation throughout, including the TS and schemars contracts.
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write};
use syn::{File, Item, visit_mut::VisitMut};

const PATTERN: &str = include_str!("cached_str.rs.in");
pub fn accepts(deps: &[Value]) -> bool {
    let active: Vec<_> = deps.iter().filter(|d| d["kind"] != "dev").collect();
    active.len() == 4
        && active.iter().all(|d| {
            let (Some(req), Some(features)) = (d["req"].as_str(), d["features"].as_array()) else {
                return false;
            };
            let supported = match d["name"].as_str() {
                Some("schemars") => req.starts_with("^0.8.") && features.is_empty(),
                Some("serde") => {
                    (req == "^1" || req.starts_with("^1."))
                        && features.iter().any(|f| f == "derive")
                        && features.iter().all(|f| f == "derive" || f == "rc")
                }
                Some("string_cache") => {
                    (req == "^0.11" || req.starts_with("^0.11.")) && features.is_empty()
                }
                Some("ts-rs") => (req == "^11" || req.starts_with("^11.")) && features.is_empty(),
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

fn debug_ranges() -> (usize, String) {
    let mut ranges = String::new();
    let mut escaped = false;
    let mut count = 0;
    for c in char::MIN..=char::MAX {
        let next = c != '\'' && c.escape_debug().count() > 1;
        if next != escaped {
            if count % 16 == 0 && count != 0 {
                ranges.push('\n');
            }
            write!(ranges, "{},", c as u32).unwrap();
            count += 1;
            escaped = next;
        }
    }
    (count, ranges)
}

pub fn translate(
    mut file: File,
    ns: &str,
    types: &mut BTreeMap<String, String>,
) -> Result<String, String> {
    StripDocs.visit_file_mut(&mut file);
    let name = file
        .items
        .iter()
        .find_map(|item| match item {
            Item::Struct(s) => Some(s.ident.to_string()),
            _ => None,
        })
        .ok_or("missing atom wrapper")?;
    if !crate::ident(&name)
        || matches!(
            name.as_str(),
            "Table" | "Slot" | "Handle" | "StringPool" | "PrimitiveTypeError"
        )
    {
        return Err("invalid atom wrapper name".into());
    }
    let expected =
        syn::parse_file(&PATTERN.replace("AtomString", &name)).map_err(|e| e.to_string())?;
    if file.into_token_stream().to_string() != expected.into_token_stream().to_string() {
        return Err("unsupported cached string storage, conversion, or wire contracts".into());
    }
    let (count, ranges) = debug_ranges();
    let body = include_str!("cached_str.blood")
        .replace("@TYPE@", &name)
        .replace("@COUNT@", &count.to_string())
        .replace("@RANGES@", &ranges);
    types.insert(name.clone(), format!("{ns}.{name}"));
    Ok(format!("namespace {ns}\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn atom_wrapper_requires_unmodified_delegation() {
        let lower =
            |s: &str| translate(syn::parse_file(s).unwrap(), "sample", &mut BTreeMap::new());
        assert!(
            lower(&PATTERN.replace("AtomString", "PromptText"))
                .unwrap()
                .contains("pub struct PromptText")
        );
        for (from, to) in [
            ("DefaultAtom", "String"),
            (
                "Cow::Borrowed(self.as_str())",
                "Cow::Owned(self.as_str().to_owned())",
            ),
            ("Self(text.into())", "Self(text.trim().into())"),
            ("String::name()", "String::inline()"),
            ("serde(transparent)", "serde(deny_unknown_fields)"),
            ("fmt::Debug::fmt", "fmt::Display::fmt"),
        ] {
            assert!(lower(&PATTERN.replace(from, to)).is_err(), "{from}");
        }
    }
}
