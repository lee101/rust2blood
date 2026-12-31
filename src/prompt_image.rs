//! Bind the prompt-image implementation only with its reviewed codecs and cache.
use super::{context_ids::parse, inside, links, string};
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub const PACKAGE: &str = "codex-utils-image";
const CONTRACTS: [(&str, &str); 3] = [
    ("lib.rs", include_str!("prompt_image.rs.in")),
    ("error.rs", include_str!("prompt_image_error.rs.in")),
    ("sanitizer.rs", include_str!("prompt_image_sanitizer.rs.in")),
];

const REGISTRY: [(&str, (&str, &[&str])); 8] = [
    ("base64", ("^0.22.1", &[])),
    ("blake3", ("^1.8.2", &[])),
    ("image", ("=0.25.9", &["jpeg", "png", "gif", "webp"])),
    ("mime_guess", ("^2.0.5", &[])),
    ("moxcms", ("=0.7.11", &["options"])),
    ("png", ("=0.18.1", &["zlib-rs"])),
    ("thiserror", ("^2.0.17", &[])),
    ("tokio", ("^1", &["fs", "rt", "rt-multi-thread", "macros"])),
];

fn cache_namespace<'a>(
    entries: &[Value],
    libs: &'a BTreeMap<String, links::Library>,
) -> Result<&'a str, String> {
    let mut required = BTreeMap::from(REGISTRY);
    let mut cache = None;
    for dep in entries.iter().filter(|d| d["kind"] != "dev") {
        let name = string(dep, "name")?;
        if !dep["kind"].is_null()
            || !dep["rename"].is_null()
            || !dep["target"].is_null()
            || dep["optional"] != false
            || dep["uses_default_features"] != (name != "image")
        {
            return Err(format!(
                "unsupported prompt-image dependency configuration: {name}"
            ));
        }
        if name == "codex-utils-cache"
            && cache.is_none()
            && dep["source"].is_null()
            && dep["req"] == "*"
            && dep["features"] == serde_json::json!([])
        {
            let lib = libs
                .get(string(dep, "path")?)
                .filter(|lib| {
                    lib.name == "codex_utils_cache" && lib.backend == links::Backend::Cache
                })
                .ok_or("missing translated prompt-image cache")?;
            cache = Some(lib.namespace.as_str());
        } else if !required.remove(name).is_some_and(|(req, features)| {
            dep["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                && dep["path"].is_null()
                && dep["req"] == req
                && dep["features"] == serde_json::json!(features)
        }) {
            return Err(format!("unsupported prompt-image dependency: {name}"));
        }
    }
    if !required.is_empty() {
        return Err("missing prompt-image dependency".into());
    }
    cache.ok_or_else(|| "missing prompt-image cache dependency".into())
}

fn check(name: &str, source: &str, contract: &str) -> Result<(), String> {
    if parse(source)?.into_token_stream().to_string()
        != parse(contract)?.into_token_stream().to_string()
    {
        return Err(format!("unsupported prompt-image implementation in {name}"));
    }
    Ok(())
}

pub fn translate(
    source: &Path,
    ns: &str,
    entries: &[Value],
    libs: &BTreeMap<String, links::Library>,
) -> Result<String, String> {
    let cache = cache_namespace(entries, libs)?;
    let dir = source.parent().ok_or("missing prompt-image directory")?;
    if source != dir.join("lib.rs") {
        return Err("expected prompt-image lib.rs".into());
    }
    for (name, contract) in CONTRACTS {
        let path = dir.join(name);
        let path = inside(dir, path.to_str().ok_or("non UTF-8 prompt-image path")?)?;
        let input = fs::read_to_string(path).map_err(|e| e.to_string())?;
        check(name, &input, contract)?;
    }
    let template = include_str!("prompt_image.blood");
    if !template.contains("@cache@") {
        return Err("prompt-image backend lacks a cache binding".into());
    }
    let body = template.replace("@cache@", cache);
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reject_prompt_image_policy_error_and_sanitizer_drift() {
        for ((name, contract), (from, to)) in CONTRACTS.into_iter().zip([
            ("max_patches: 2_500", "max_patches: 3_000"),
            ("ImageError::Decoding", "ImageError::Encoding"),
            (
                "pixels > MAX_DECODED_PIXELS",
                "pixels >= MAX_DECODED_PIXELS",
            ),
        ]) {
            check(name, &format!("// comment\n{contract}"), contract).unwrap();
            let changed = contract.replace(from, to);
            assert!(check(name, &changed, contract).is_err(), "{name}");
        }
    }

    #[test]
    fn require_exact_codecs_and_a_translated_cache() {
        let mut deps = Vec::from(REGISTRY.map(|(name, (req, features))| {
            json!({
                "name": name, "req": req, "features": features,
                "source": "registry+https://github.com/rust-lang/crates.io-index",
                "optional": false, "uses_default_features": name != "image"
            })
        }));
        deps.push(json!({
            "name":"codex-utils-cache", "path":"cache", "req":"*", "features":[],
            "optional":false, "uses_default_features":true
        }));
        let mut libs = BTreeMap::from([(
            "cache".to_owned(),
            links::Library {
                name: "codex_utils_cache".into(),
                namespace: "fixture.cache".into(),
                backend: links::Backend::Cache,
                ..Default::default()
            },
        )]);
        assert_eq!(cache_namespace(&deps, &libs).unwrap(), "fixture.cache");
        for (name, key, value) in [
            ("image", "uses_default_features", json!(true)),
            ("png", "features", json!([])),
            ("moxcms", "req", json!("^0.7.11")),
            ("tokio", "optional", json!(true)),
            ("codex-utils-cache", "path", json!("unknown")),
        ] {
            let mut changed = deps.clone();
            let dep = changed.iter_mut().find(|d| d["name"] == name).unwrap();
            dep[key] = value;
            assert!(cache_namespace(&changed, &libs).is_err(), "{name}");
        }
        assert!(cache_namespace(&deps[1..], &libs).is_err());
        libs.get_mut("cache").unwrap().backend = links::Backend::Generic;
        assert!(cache_namespace(&deps, &libs).is_err());
    }
}
