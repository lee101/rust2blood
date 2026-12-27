//! Specialize Tokio's guarded LRU and Arc<OnceLock<V>> into scoped Blood
//! mutex callbacks and separately owned initialization cells.
use quote::ToTokens;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use syn::{File, visit_mut::VisitMut};

const CACHE: &str = include_str!("cache.rs.in");
pub fn accepts(deps: &[Value]) -> bool {
    let active: Vec<_> = deps.iter().filter(|d| d["kind"] != "dev").collect();
    active.len() == 3
        && active.iter().all(|d| {
            let (Some(version), Some(features)) = (d["req"].as_str(), d["features"].as_array())
            else {
                return false;
            };
            let compatible = match d["name"].as_str() {
                Some("lru") => version.starts_with("^0.18.") && features.is_empty(),
                Some("sha1") => version.starts_with("^0.10.") && features.is_empty(),
                Some("tokio") => {
                    (version == "^1" || version.starts_with("^1."))
                        && features
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<BTreeSet<_>>()
                            == BTreeSet::from(["sync", "rt", "rt-multi-thread"])
                }
                _ => false,
            };
            compatible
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

pub fn translate(
    mut file: File,
    ns: &str,
    types: &mut BTreeMap<String, String>,
    exports: &mut BTreeMap<String, usize>,
) -> Result<String, String> {
    StripDocs.visit_file_mut(&mut file);
    let expected = syn::parse_file(CACHE).map_err(|e| e.to_string())?;
    if file.into_token_stream().to_string() != expected.into_token_stream().to_string() {
        return Err("unsupported LRU cache guard, initialization, or digest semantics".into());
    }
    exports.insert("sha1_digest".into(), 1);
    types.insert("BlockingLruCache".into(), format!("{ns}.BlockingLruCache"));
    Ok(format!("namespace {ns}\n{}", include_str!("cache.blood")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_runtime_and_initialization_contract() {
        let lower = |text: &str| {
            translate(
                syn::parse_file(text).unwrap(),
                "cache",
                &mut BTreeMap::new(),
                &mut BTreeMap::new(),
            )
        };
        assert!(lower(CACHE).unwrap().contains("std.crypto.sha1(bytes)"));
        for (from, to) in [
            ("guard.get(&key)", "guard.peek(&key)"),
            ("guard.pop(key)", "guard.get(key)"),
            ("value()?", "value().unwrap()"),
            ("LruCache::unbounded()", "LruCache::new(capacity)"),
            ("tokio::runtime::Handle::try_current().ok()?;", ""),
            ("entry.get_or_init(value)", "entry.get_or_init(other)"),
            ("hasher.update(bytes)", "hasher.update([])"),
        ] {
            assert!(lower(&CACHE.replace(from, to)).is_err(), "{from}");
        }
    }
}
