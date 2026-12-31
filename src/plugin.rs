//! Bind only hook declarations from config and protocol; link the four path and plugin libraries.
use super::{array, context_ids, inside, links, string};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub const PACKAGE: &str = "codex-plugin";
const PROTOCOL: &str = "codex-protocol";
const CONFIG: &str = "codex-config";
const ABS: &str = "codex-utils-absolute-path";
const URI: &str = "codex-utils-path-uri";
const UTIL: &str = "codex-utils-plugins";
const COMMON: &str = "codex-core-plugin-common";
const SOURCES: &[(&str, &str)] = &[
    ("lib.rs", include_str!("plugin/lib.rs.in")),
    (
        "bundled_hooks.rs",
        include_str!("plugin/bundled_hooks.rs.in"),
    ),
    ("load_outcome.rs", include_str!("plugin/load_outcome.rs.in")),
    ("manifest.rs", include_str!("plugin/manifest.rs.in")),
    ("provider.rs", include_str!("plugin/provider.rs.in")),
];
const EVENTS: &[(&str, &str)] = &[
    ("lib.rs", "pub mod hooks; pub mod protocol;"),
    ("hooks.rs", include_str!("plugin/hooks.rs.in")),
    ("protocol.rs", include_str!("plugin/event.rs.in")),
];
const HOOK_CONFIG: &[(&str, &str)] = &[
    (
        "lib.rs",
        "mod hook_config; pub use hook_config::HookEventsToml; pub use hook_config::HooksFile; pub use hook_config::HookHandlerConfig;",
    ),
    ("hook_config.rs", include_str!("plugin/config.rs.in")),
];

fn plain(d: &Value) -> bool {
    d["kind"].is_null()
        && d["target"].is_null()
        && d["rename"].is_null()
        && d["optional"] == false
        && d["uses_default_features"] == true
        && d["features"] == serde_json::json!([])
}

fn local(d: &Value) -> bool {
    plain(d) && d["req"] == "*" && d["source"].is_null() && d["path"].is_string()
}

pub fn bound(pkg: &Value, d: &Value) -> bool {
    pkg["name"] == PACKAGE && (d["name"] == PROTOCOL || d["name"] == CONFIG) && local(d)
}

fn dependencies(pkg: &Value) -> Result<BTreeMap<&str, &str>, String> {
    let entries = array(pkg, "dependencies")?;
    if entries.len() != 8 {
        return Err("unexpected plugin dependencies".into());
    }
    let dep = |name: &str| {
        entries
            .iter()
            .find(|d| d["name"] == name)
            .ok_or_else(|| format!("missing plugin dependency {name}"))
    };
    for (name, version) in [("serde_json", "^1.0.157"), ("thiserror", "^2.0.17")] {
        let d = dep(name)?;
        if !plain(d)
            || d["req"] != version
            || d["source"] != "registry+https://github.com/rust-lang/crates.io-index"
            || !d["path"].is_null()
        {
            return Err(format!("unsupported plugin dependency {name}"));
        }
    }
    let mut paths = BTreeMap::new();
    for name in [PROTOCOL, CONFIG, ABS, URI, UTIL, COMMON] {
        let d = dep(name)?;
        if !local(d) {
            return Err(format!("unsupported plugin path dependency {name}"));
        }
        paths.insert(name, string(d, "path")?);
    }
    Ok(paths)
}

fn check(target: &Target, source: &str, expected: &str, complete: bool) -> Result<(), String> {
    let mut file = context_ids::parse(source)?;
    target.resolve(&mut file)?;
    if !complete {
        return context_ids::require(&file, expected)
            .map_err(|_| "unsupported plugin hook binding".into());
    }
    if file.into_token_stream().to_string()
        != context_ids::parse(expected)?
            .into_token_stream()
            .to_string()
    {
        return Err("unsupported plugin implementation".into());
    }
    Ok(())
}

pub fn translate(
    root: &Path,
    ns: &str,
    target: &Target,
    pkg: &Value,
    members: &[&Value],
    libs: &BTreeMap<String, links::Library>,
) -> Result<(String, String), String> {
    if !target.dependency(r#"cfg(all(unix,not(windows),target_os="linux"))"#, "")? {
        return Err("plugin requires a Linux target".into());
    }
    let paths = dependencies(pkg)?;
    let linked = |name: &str, backend| {
        libs.get(paths[name])
            .filter(|l| l.name == name.replace('-', "_") && l.backend == backend)
            .map(|l| l.namespace.as_str())
            .ok_or_else(|| format!("missing translated {name} for plugin"))
    };
    let abs = linked(ABS, links::Backend::AbsolutePaths)?;
    let util = linked(UTIL, links::Backend::PluginUtils)?;
    let common = linked(COMMON, links::Backend::PluginCommon)?;
    let uri = linked(URI, links::Backend::PathUris)?;
    for (name, sources) in [
        (PACKAGE, SOURCES),
        (PROTOCOL, EVENTS),
        (CONFIG, HOOK_CONFIG),
    ] {
        let member = members
            .iter()
            .find(|p| p["name"] == name)
            .ok_or_else(|| format!("missing plugin workspace member {name}"))?;
        let manifest = inside(root, string(member, "manifest_path")?)?;
        let dir = manifest.parent().ok_or("missing package directory")?;
        if name == CONFIG
            && !array(member, "dependencies")?
                .iter()
                .any(|d| d["name"] == PROTOCOL && local(d) && d["path"] == paths[PROTOCOL])
        {
            return Err("plugin hook configuration must reexport the same protocol".into());
        }
        let targets = array(member, "targets")?
            .iter()
            .filter(|t| t["kind"] != serde_json::json!(["example"]))
            .collect::<Vec<_>>();
        let [lib] = targets.as_slice() else {
            return Err(format!("expected one library for {name}"));
        };
        if (name != PACKAGE && dir != Path::new(paths[name]))
            || manifest != dir.join("Cargo.toml")
            || lib["kind"] != serde_json::json!(["lib"])
            || lib["name"] != name.replace('-', "_")
            || inside(dir, string(lib, "src_path")?)? != dir.join("src/lib.rs")
        {
            return Err(format!("unsupported plugin library {name}"));
        }
        for &(module, expected) in sources {
            let path = dir.join("src").join(module);
            if inside(dir, path.to_str().ok_or("non-UTF8 plugin path")?)? != path {
                return Err(format!("unexpected {name} module path {module}"));
            }
            let source = fs::read_to_string(path).map_err(|e| e.to_string())?;
            check(target, &source, expected, name == PACKAGE)
                .map_err(|e| format!("{name}/{module}: {e}"))?;
        }
    }
    let body = include_str!("plugin.blood")
        .replace("@ABS@", abs)
        .replace("@UTIL@", util)
        .replace("@COMMON@", common)
        .replace("@URI@", uri);
    Ok((format!("namespace {ns}\n\n{body}"), common.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reject_plugin_and_hook_contract_drift() {
        let linux = Target::parse(
            "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        for &(_, expected) in SOURCES.iter().chain(EVENTS).chain(HOOK_CONFIG) {
            check(
                &linux,
                &format!("{expected}\n#[cfg(test)] mod tests;"),
                expected,
                true,
            )
            .unwrap();
        }
        for (expected, from, to, complete) in [
            (SOURCES[0].1, "AppConnectorId", "ConnectorId", true),
            (SOURCES[1].1, "McpTool", "Tool", true),
            (SOURCES[2].1, "1024", "1025", true),
            (SOURCES[3].1, "PluginManifestHooks", "Hooks", true),
            (SOURCES[4].1, "ResolvedPluginError", "Error", true),
            (EVENTS[1].1, "McpTool", "Tool", false),
            (EVENTS[2].1, "PreToolUse", "ToolUse", false),
            (HOOK_CONFIG[1].1, "deny_unknown_fields", "default", false),
        ] {
            let changed = expected.replace(from, to);
            assert!(
                check(&linux, &changed, expected, complete).is_err(),
                "{from}"
            );
        }
    }

    #[test]
    fn order_keeps_plugin_libraries_and_limits_projections() {
        let local = |name: &str| {
            json!({"name":name,"path":format!("/{name}"),"req":"*",
            "features":[],"uses_default_features":true,"optional":false})
        };
        let registry = |name: &str, req: &str| {
            json!({"name":name,"req":req,"features":[],"uses_default_features":true,
            "optional":false,"source":"registry+https://github.com/rust-lang/crates.io-index"})
        };
        let pkg = json!({"name":PACKAGE,"id":"plugin","manifest_path":"/plugin/Cargo.toml",
            "dependencies":[local(PROTOCOL),local(CONFIG),local(ABS),local(URI),
                local(UTIL), local(COMMON),
                registry("serde_json","^1.0.157"), registry("thiserror","^2.0.17")]});
        assert_eq!(
            dependencies(&pkg).unwrap()[ABS],
            "/codex-utils-absolute-path"
        );
        for (index, field, value) in [
            (0, "rename", json!("other")),
            (1, "optional", json!(true)),
            (2, "features", json!(["other"])),
            (3, "kind", json!("build")),
            (4, "req", json!("^3")),
            (5, "uses_default_features", json!(false)),
            (6, "features", json!(["derive"])),
        ] {
            let mut changed = pkg.clone();
            changed["dependencies"][index][field] = value;
            assert!(dependencies(&changed).is_err(), "{field}");
        }
        let mut members = [PROTOCOL, CONFIG, ABS, URI, UTIL, COMMON].map(|name|
            json!({"name":name,"id":name,"manifest_path":format!("/{name}/Cargo.toml"),"dependencies":[]})
        ).to_vec();
        members.push(pkg.clone());
        let refs = members.iter().collect::<Vec<_>>();
        let ordered = links::order(&refs, Some(PACKAGE), None).unwrap();
        assert_eq!(
            ordered
                .iter()
                .map(|v| v["name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [ABS, URI, UTIL, COMMON, PACKAGE]
        );
        for name in [PROTOCOL, CONFIG] {
            let mut dep = local(name);
            assert!(bound(&pkg, &dep));
            dep["features"] = json!(["other"]);
            assert!(!bound(&pkg, &dep));
        }
    }
}
