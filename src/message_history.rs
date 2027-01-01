//! Checked Unix message history, including the two active config types.
use super::{array, context_ids, inside, provider_services::check, string};
use crate::target::Target;
use serde_json::{Value, json};
use std::{fs, path::Path};

pub const PACKAGE: &str = "codex-message-history";
const CONFIG: &str = "codex-config";
const TYPES: &str = include_str!("message_history/config.rs.in");
const SOURCES: &[(&str, &str)] = &[
    ("lib.rs", include_str!("message_history/lib.rs.in")),
    ("batch.rs", include_str!("message_history/batch.rs.in")),
];
const EXTERNAL: &[(&str, &str, &[&str])] = &[
    ("memchr", "^2.7.6", &[]),
    ("serde", "^1", &["rc", "derive"]),
    ("serde_json", "^1.0.157", &[]),
    ("tokio", "^1", &["fs", "io-util", "rt"]),
    ("tracing", "^0.1.44", &["log"]),
];

fn plain(dep: &Value) -> bool {
    dep["kind"].is_null()
        && dep["target"].is_null()
        && dep["rename"].is_null()
        && dep["optional"] == false
        && dep["uses_default_features"] == true
}

pub fn bound(pkg: &Value, dep: &Value) -> bool {
    pkg["name"] == PACKAGE
        && dep["name"] == CONFIG
        && plain(dep)
        && dep["path"].is_string()
        && dep["source"].is_null()
        && dep["req"] == "*"
        && dep["features"] == json!([])
}

fn dependencies(pkg: &Value) -> Result<&Path, String> {
    let deps = array(pkg, "dependencies")?;
    if deps.len() != EXTERNAL.len() + 1
        || !EXTERNAL.iter().all(|&(name, version, features)| {
            deps.iter().any(|d| {
                plain(d)
                    && d["name"] == name
                    && d["req"] == version
                    && d["path"].is_null()
                    && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                    && d["features"] == json!(features)
            })
        })
    {
        return Err("unsupported message-history dependencies".into());
    }
    let config = deps
        .iter()
        .find(|d| bound(pkg, d))
        .ok_or("expected message-history config path")?;
    Ok(Path::new(string(config, "path")?))
}

fn library<'a>(root: &Path, pkg: &'a Value) -> Result<&'a Path, String> {
    let name = string(pkg, "name")?;
    let manifest = string(pkg, "manifest_path")?;
    let dir = Path::new(manifest)
        .parent()
        .ok_or("missing message-history package dir")?;
    let mut targets = array(pkg, "targets")?
        .iter()
        .filter(|t| name == PACKAGE || t["kind"] != json!(["example"]));
    let lib = targets.next().ok_or("expected library")?;
    if targets.next().is_some()
        || lib["kind"] != json!(["lib"])
        || lib["name"] != name.replace('-', "_")
        || lib["edition"] != "2024"
        || inside(root, manifest)? != dir.join("Cargo.toml")
        || inside(dir, string(lib, "src_path")?)? != dir.join("src/lib.rs")
    {
        return Err(format!("unsupported message-history library target {name}"));
    }
    Ok(dir)
}

fn read(dir: &Path, name: &str) -> Result<String, String> {
    let path = dir.join("src").join(name);
    if inside(dir, path.to_str().ok_or("non-UTF-8 message-history path")?)? != path {
        return Err(format!("unexpected message-history module path {name}"));
    }
    fs::read_to_string(path).map_err(|e| e.to_string())
}

fn projection(target: &Target, source: &str, expected: &str) -> Result<(), String> {
    let mut file = context_ids::parse(source)?;
    target.resolve(&mut file)?;
    context_ids::require(&file, expected)
        .map_err(|_| "unsupported message-history config binding".into())
}

fn supported_target(target: &Target) -> Result<bool, String> {
    target.dependency(
        r#"cfg(all(unix,not(windows),target_pointer_width="64",any(target_os="macos",all(target_os="linux",target_env="gnu"))))"#,
        "",
    )
}

pub fn translate(
    root: &Path,
    ns: &str,
    target: &Target,
    pkg: &Value,
    members: &[&Value],
) -> Result<String, String> {
    if !supported_target(target)? {
        return Err("message-history requires 64-bit macOS or GNU/Linux".into());
    }
    let dir = library(root, pkg)?;
    let config = members
        .iter()
        .find(|p| p["name"] == CONFIG)
        .ok_or("missing message-history config")?;
    let config_dir = library(root, config)?;
    if dependencies(pkg)? != config_dir || pkg["features"] != json!({}) {
        return Err("unsupported message-history config path or features".into());
    }
    for &(name, expected) in SOURCES {
        check(target, &read(dir, name)?, expected).map_err(|e| format!("{PACKAGE}/{name}: {e}"))?;
    }
    projection(target, &read(config_dir, "lib.rs")?, "pub mod types;")?;
    projection(target, &read(config_dir, "types.rs")?, TYPES)?;
    let body = concat!(
        include_str!("message_history.blood"),
        "\n",
        include_str!("json_surrogates.blood")
    );
    if include_str!("message_history.blood").trim().is_empty() {
        return Err("missing message-history backend".into());
    }
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_targets_use_the_checked_unix_contract() {
        let mac = "unix\ntarget_os=\"macos\"\ntarget_arch=\"aarch64\"\ntarget_pointer_width=\"64\"\ntarget_env=\"\"";
        let linux = mac
            .replace("macos", "linux")
            .replace("target_env=\"\"", "target_env=\"gnu\"");
        for cfg in [mac, &linux] {
            let target = Target::parse(cfg).unwrap();
            assert!(supported_target(&target).unwrap());
            for &(_, source) in SOURCES {
                check(&target, source, source).unwrap();
            }
        }
        assert!(Target::parse(&mac.replace("\"64\"", "\"32\"")).is_err());
        for cfg in [mac.replace("macos", "ios"), linux.replace("gnu", "musl")] {
            assert!(!supported_target(&Target::parse(&cfg).unwrap()).unwrap());
        }
    }

    #[test]
    fn guards_append_batch_and_config_semantics() {
        let target = Target::parse("unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"\ntarget_env=\"gnu\"").unwrap();
        for &(name, source) in SOURCES {
            check(&target, source, source).unwrap();
            let edit = if name == "lib.rs" { "0.8" } else { "128" };
            assert!(check(&target, &source.replace(edit, "1"), source).is_err());
        }
        projection(&target, TYPES, TYPES).unwrap();
        for (old, new) in [
            ("SaveAll", "Disabled"),
            ("Option<usize>", "Option<u32>"),
            ("#[default]", ""),
        ] {
            assert!(projection(&target, &TYPES.replace(old, new), TYPES).is_err());
        }
        assert!(projection(&target, "mod types;", "pub mod types;").is_err());
    }

    #[test]
    fn projects_only_the_direct_unmodified_config_dependency() {
        let mut deps = vec![
            json!({"name":CONFIG,"req":"*","optional":false,"uses_default_features":true,"features":[],"path":"/ws/config"}),
        ];
        for &(name, req, features) in EXTERNAL {
            deps.push(json!({"name":name,"req":req,"optional":false,"uses_default_features":true,"features":features,"source":"registry+https://github.com/rust-lang/crates.io-index"}));
        }
        let pkg = json!({"name":PACKAGE,"dependencies":deps});
        assert_eq!(dependencies(&pkg).unwrap(), Path::new("/ws/config"));
        let mut changed = pkg.clone();
        changed["dependencies"][2]["features"] = json!(["derive"]);
        assert!(dependencies(&changed).is_err());
        let mut aliased = pkg.clone();
        aliased["dependencies"][0]["rename"] = json!("other");
        assert!(dependencies(&aliased).is_err());
        assert!(!bound(&json!({"name":"another-package"}), &deps[0]));
    }
}
