//! Translate codex-utils-sandbox-summary using codex_utils_path_uri and narrow protocol types.
use super::{
    context_ids::{inline_protocol, parse},
    inside, links, string,
};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub const PACKAGE: &str = "codex-utils-sandbox-summary";
const CONTRACT: &str = include_str!("sandbox_summary.rs.in");

fn check(target: &Target, sources: [&str; 2]) -> Result<(), String> {
    for (source, expected) in sources.into_iter().zip(CONTRACT.split("// ---")) {
        let mut file = parse(source)?;
        let mut reference = parse(expected)?;
        target.resolve(&mut file)?;
        target.resolve(&mut reference)?;
        if file.into_token_stream().to_string() != reference.into_token_stream().to_string() {
            return Err("unsupported sandbox summary policy".into());
        }
    }
    Ok(())
}

pub fn translate(
    pkg: &Value,
    source: &Path,
    target: &Target,
    ns: &str,
    entries: &[Value],
    libs: &BTreeMap<String, links::Library>,
) -> Result<String, String> {
    let mut uris = None;
    let mut protocol = false;
    for d in entries.iter().filter(|d| d["kind"] != "dev") {
        if !d["kind"].is_null()
            || !d["rename"].is_null()
            || !d["target"].is_null()
            || d["optional"] != false
            || d["uses_default_features"] != true
        {
            return Err("unsupported sandbox summary dependency configuration".into());
        }
        match string(d, "name")? {
            "codex-protocol" if inline_protocol(pkg, d) => protocol = true,
            "codex-utils-path-uri" if d["features"] == serde_json::json!([]) => {
                uris = libs.get(string(d, "path")?).filter(|l| {
                    l.backend == links::Backend::PathUris && l.name == "codex_utils_path_uri"
                });
            }
            _ => return Err("unsupported sandbox summary dependency".into()),
        }
    }
    let (Some(uris), true) = (uris, protocol) else {
        return Err("missing sandbox summary dependencies".into());
    };
    let dir = source.parent().ok_or("missing sandbox summary directory")?;
    let module = inside(
        dir,
        dir.join("sandbox_summary.rs")
            .to_str()
            .ok_or("non-UTF8 sandbox summary path")?,
    )?;
    let read = |p: &Path| fs::read_to_string(p).map_err(|e| e.to_string());
    check(target, [&read(source)?, &read(&module)?])?;
    Ok(format!(
        "namespace {ns}\n\n{}",
        include_str!("sandbox_summary.blood").replace("@uris@", &uris.namespace)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_sandbox_summary_contract_and_rejects_drift() {
        let target = Target::parse(
            "unix\ntarget_os=\"macos\"\ntarget_arch=\"aarch64\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        let mut parts = CONTRACT.split("// ---");
        let files = [parts.next().unwrap(), parts.next().unwrap()];
        check(&target, files).unwrap();
        let altered = [files[0], &files[1].replace("danger-full-access", "full")];
        assert!(check(&target, altered).is_err());
    }
}
