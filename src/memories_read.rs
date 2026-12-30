//! Translate codex-memories-read using codex_utils_absolute_path and narrow protocol bindings.
use super::{
    context_ids::{inline_protocol, parse},
    inside, links, string,
};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub const PACKAGE: &str = "codex-memories-read";
const CONTRACT: &str = include_str!("memories_read.rs.in");

fn check(target: &Target, sources: [&str; 5]) -> Result<(), String> {
    for (source, expected) in sources.into_iter().zip(CONTRACT.split("// ---")) {
        let mut file = parse(source)?;
        let mut reference = parse(expected)?;
        target.resolve(&mut file)?;
        target.resolve(&mut reference)?;
        if file.into_token_stream().to_string() != reference.into_token_stream().to_string() {
            return Err("unsupported memories-read source".into());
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
    let mut paths = None;
    let mut protocol = false;
    let mut shell = false;
    for d in entries.iter().filter(|d| d["kind"] != "dev") {
        if !d["kind"].is_null()
            || !d["rename"].is_null()
            || !d["target"].is_null()
            || d["optional"] != false
            || d["uses_default_features"] != true
        {
            return Err("unsupported memories-read dependency configuration".into());
        }
        match string(d, "name")? {
            "codex-protocol" if inline_protocol(pkg, d) => protocol = true,
            "codex-shell-command" if inline_protocol(pkg, d) => shell = true,
            "codex-utils-absolute-path" if d["features"] == serde_json::json!([]) => {
                paths = libs.get(string(d, "path")?).filter(|l| {
                    l.backend == links::Backend::AbsolutePaths
                        && l.name == "codex_utils_absolute_path"
                });
            }
            _ => return Err("unsupported memories-read dependency".into()),
        }
    }
    let (Some(paths), true, true) = (paths, protocol, shell) else {
        return Err("missing memories-read dependencies".into());
    };
    let dir = source.parent().ok_or("missing memories-read directory")?;
    let read = |name: &str| -> Result<String, String> {
        let p = inside(
            dir,
            dir.join(name)
                .to_str()
                .ok_or("non-UTF8 memories-read path")?,
        )?;
        fs::read_to_string(p).map_err(|e| e.to_string())
    };
    check(
        target,
        [
            &fs::read_to_string(source).map_err(|e| e.to_string())?,
            &read("metrics.rs")?,
            &read("prompts.rs")?,
            &read("citations.rs")?,
            &read("usage.rs")?,
        ],
    )?;
    Ok(format!(
        "namespace {ns}\n\n{}",
        include_str!("memories_read.blood").replace("@paths@", &paths.namespace)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_memories_read_contract_and_rejects_drift() {
        let target = Target::parse(
            "unix\ntarget_os=\"macos\"\ntarget_arch=\"aarch64\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        let mut parts = CONTRACT.split("// ---");
        let files = [
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
        ];
        check(&target, files).unwrap();
        let altered = [
            files[0],
            files[1],
            files[2],
            &files[3].replace("<rollout_ids>", "<ids>"),
            files[4],
        ];
        assert!(check(&target, altered).is_err());
    }
}
