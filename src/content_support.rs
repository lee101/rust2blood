//! Reuse the checked protocol ContentItem owned by context-fragments.
use super::{
    context_ids::{inline_protocol, parse},
    links, string,
};
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub const PACKAGE: &str = "codex-protocol-test-support";
const SOURCE: &str = include_str!("content_support.rs.in");

pub fn protocol_path<'a>(pkg: &Value, deps: &'a [Value]) -> Result<&'a str, String> {
    let dep = deps
        .iter()
        .find(|d| inline_protocol(pkg, d))
        .ok_or("missing ContentItem protocol")?;
    string(dep, "path")
}

pub fn namespace<'a>(
    pkg: &Value,
    deps: &[Value],
    libs: &'a BTreeMap<String, links::Library>,
) -> Result<&'a str, String> {
    let path = protocol_path(pkg, deps)?;
    libs.values()
        .find(|l| {
            l.content_protocol.as_deref() == Some(path) && l.name == "codex_context_fragments"
        })
        .map(|l| l.namespace.as_str())
        .ok_or_else(|| "missing matching ContentItem translation".into())
}

fn check(src: &str) -> Result<(), String> {
    if parse(src)?.into_token_stream().to_string() != parse(SOURCE)?.into_token_stream().to_string()
    {
        return Err("unsupported ContentItem assertion or caller policy".into());
    }
    Ok(())
}

pub fn translate(
    pkg: &Value,
    src: &Path,
    ns: &str,
    deps: &[Value],
    libs: &BTreeMap<String, links::Library>,
) -> Result<String, String> {
    if deps.len() != 1 {
        return Err("unsupported protocol test dependencies".into());
    }
    let owner = namespace(pkg, deps, libs)?;
    check(&fs::read_to_string(src).map_err(|e| e.to_string())?)?;
    Ok(format!(
        "namespace {ns}\n\n{}",
        include_str!("content_support.blood").replace("@OWNER@", owner)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_changed_assertion_or_caller_tracking() {
        check(SOURCE).unwrap();
        for (from, to) in [
            ("expected text content", "bad"),
            ("track_caller", "inline"),
            ("into_text", "to_text"),
            (
                "Some(text) => text",
                "Some(text) => text.trim().to_string()",
            ),
        ] {
            assert!(check(&SOURCE.replace(from, to)).is_err());
        }
    }

    #[test]
    fn never_mix_protocol_workspaces() {
        let pkg = serde_json::json!({"name":PACKAGE});
        let dep = serde_json::json!({"name":"codex-protocol","path":"/a","features":[],"uses_default_features":true,"optional":false});
        let mut libs = BTreeMap::new();
        let mut owner = links::Library {
            name: "codex_context_fragments".into(),
            namespace: "app.fragments".into(),
            content_protocol: Some("/b".into()),
            ..Default::default()
        };
        libs.insert("other".into(), owner);
        assert!(namespace(&pkg, std::slice::from_ref(&dep), &libs).is_err());
        owner = libs.remove("other").unwrap();
        owner.content_protocol = Some("/a".into());
        libs.insert("same".into(), owner);
        assert_eq!(namespace(&pkg, &[dep], &libs).unwrap(), "app.fragments");
    }
}
