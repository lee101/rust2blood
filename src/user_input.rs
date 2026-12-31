//! Bind protocol media declarations and the injected filesystem interface only.
//! Image conversion and path handling must link to their translated libraries.
use super::{array, context_ids, inside, links, string};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub const PACKAGE: &str = "codex-user-input";
const PROTOCOL: &str = "codex-protocol";
const FILESYSTEM: &str = "codex-file-system";
const IMAGE: &str = "codex-utils-image";
const URI: &str = "codex-utils-path-uri";
const SOURCES: &[(&str, &str)] = &[
    ("lib.rs", include_str!("user_input/lib.rs.in")),
    (
        "local_media.rs",
        include_str!("user_input/local_media.rs.in"),
    ),
    (
        "resolved_user_input.rs",
        include_str!("user_input/resolved_user_input.rs.in"),
    ),
];
const MEDIA: &[(&str, &str)] = &[
    ("lib.rs", "pub mod models; pub mod user_input;"),
    ("models.rs", include_str!("user_input/models.rs.in")),
    (
        "models/item_metadata.rs",
        include_str!("user_input/metadata.rs.in"),
    ),
    ("user_input.rs", include_str!("user_input/wire.rs.in")),
];
const ACCESS: &[(&str, &str)] = &[
    ("lib.rs", include_str!("user_input/filesystem.rs.in")),
    (
        "environment_accessor.rs",
        include_str!("user_input/accessor.rs.in"),
    ),
];

fn plain(d: &Value, defaults: bool, features: &[&str]) -> bool {
    d["kind"].is_null()
        && d["target"].is_null()
        && d["rename"].is_null()
        && d["optional"] == false
        && d["uses_default_features"] == defaults
        && d["features"] == serde_json::json!(features)
}

fn local(d: &Value) -> bool {
    plain(d, true, &[]) && d["req"] == "*" && d["source"].is_null() && d["path"].is_string()
}

pub fn bound(pkg: &Value, d: &Value) -> bool {
    pkg["name"] == PACKAGE && (d["name"] == PROTOCOL || d["name"] == FILESYSTEM) && local(d)
}

fn dependencies(pkg: &Value) -> Result<BTreeMap<&str, &str>, String> {
    let entries = array(pkg, "dependencies")?;
    if entries.len() != 7 {
        return Err("unexpected user input dependencies".into());
    }
    let dep = |name: &str| {
        entries
            .iter()
            .find(|d| d["name"] == name)
            .ok_or_else(|| format!("missing user input dependency {name}"))
    };
    for (name, version, defaults, features) in [
        ("derive_more", "^2", true, &["debug"][..]),
        ("futures", "^0.3", false, &[][..]),
        ("serde", "^1", true, &["rc", "derive"][..]),
    ] {
        let d = dep(name)?;
        if !plain(d, defaults, features)
            || d["req"] != version
            || d["source"] != "registry+https://github.com/rust-lang/crates.io-index"
            || !d["path"].is_null()
        {
            return Err(format!("unsupported user input dependency {name}"));
        }
    }
    let mut paths = BTreeMap::new();
    for name in [PROTOCOL, FILESYSTEM, IMAGE, URI] {
        let d = dep(name)?;
        if !local(d) {
            return Err(format!("unsupported user input path dependency {name}"));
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
            .map_err(|_| "unsupported media or filesystem binding".into());
    }
    if file.into_token_stream().to_string()
        != context_ids::parse(expected)?
            .into_token_stream()
            .to_string()
    {
        return Err("unsupported user input implementation".into());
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
) -> Result<String, String> {
    if !target.dependency(r#"cfg(all(unix,not(windows),target_os="linux"))"#, "")? {
        return Err("user input requires a Linux target".into());
    }
    let paths = dependencies(pkg)?;
    let linked = |name: &str, backend| {
        libs.get(paths[name])
            .filter(|l| l.name == name.replace('-', "_") && l.backend == backend)
            .map(|l| l.namespace.as_str())
            .ok_or_else(|| format!("missing translated {name} for user input"))
    };
    let image = linked(IMAGE, links::Backend::PromptImage)?;
    let uri = linked(URI, links::Backend::PathUris)?;
    for (name, sources) in [(PACKAGE, SOURCES), (PROTOCOL, MEDIA), (FILESYSTEM, ACCESS)] {
        let member = members
            .iter()
            .find(|p| p["name"] == name)
            .ok_or_else(|| format!("missing user input workspace member {name}"))?;
        let manifest = inside(root, string(member, "manifest_path")?)?;
        let dir = manifest.parent().ok_or("missing package directory")?;
        let [lib] = array(member, "targets")? else {
            return Err(format!("expected one library for {name}"));
        };
        if (name != PACKAGE && dir != Path::new(paths[name]))
            || manifest != dir.join("Cargo.toml")
            || lib["kind"] != serde_json::json!(["lib"])
            || lib["name"] != name.replace('-', "_")
            || inside(dir, string(lib, "src_path")?)? != dir.join("src/lib.rs")
        {
            return Err(format!("unsupported user input library {name}"));
        }
        for &(module, expected) in sources {
            let path = dir.join("src").join(module);
            if inside(dir, path.to_str().ok_or("non-UTF8 user input path")?)? != path {
                return Err(format!("unexpected {name} module path {module}"));
            }
            let source = fs::read_to_string(path).map_err(|e| e.to_string())?;
            check(target, &source, expected, name == PACKAGE)
                .map_err(|e| format!("{name}/{module}: {e}"))?;
        }
    }
    let body = include_str!("user_input.blood")
        .replace("@IMAGE@", image)
        .replace("@URI@", uri);
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reject_user_input_and_media_contract_drift() {
        let linux = Target::parse(
            "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        for &(_, expected) in SOURCES.iter().chain(MEDIA).chain(ACCESS) {
            check(
                &linux,
                &format!("{expected}\n#[cfg(test)] mod tests;"),
                expected,
                true,
            )
            .unwrap();
        }
        for (expected, from, to, complete) in [
            (SOURCES[1].1, "audio/wav", "audio/x-wav", true),
            (SOURCES[2].1, "user.audio", "user.voice", true),
            (MEDIA[1].1, "50 * 1024", "40 * 1024", false),
            (MEDIA[2].1, "hook: false", "hook: true", false),
            (MEDIA[3].1, "LocalImage", "NewImage", false),
            (
                ACCESS[0].1,
                "follow_symlinks: true",
                "follow_symlinks: false",
                false,
            ),
            (ACCESS[1].1, "read_file_stream", "read_stream", false),
        ] {
            let changed = expected.replace(from, to);
            assert!(
                check(&linux, &changed, expected, complete).is_err(),
                "{from}"
            );
        }
    }

    #[test]
    fn order_keeps_image_and_uri_libraries_and_limits_projections() {
        let local = |name: &str| {
            json!({"name":name,"path":format!("/{name}"),"req":"*",
            "features":[],"uses_default_features":true,"optional":false})
        };
        let registry = |name: &str, req: &str, defaults: bool, features: &[&str]| {
            json!({"name":name,"req":req,"features":features,"uses_default_features":defaults,
            "optional":false,"source":"registry+https://github.com/rust-lang/crates.io-index"})
        };
        let pkg = json!({"name":PACKAGE,"id":"inputs","manifest_path":"/inputs/Cargo.toml",
            "dependencies":[local(PROTOCOL),local(FILESYSTEM),local(IMAGE),local(URI),
                registry("derive_more","^2",true,&["debug"]),
                registry("futures","^0.3",false,&[]),
                registry("serde","^1",true,&["rc","derive"])]});
        assert_eq!(dependencies(&pkg).unwrap()[IMAGE], "/codex-utils-image");
        for (index, field, value) in [
            (0, "rename", json!("other")),
            (1, "optional", json!(true)),
            (2, "features", json!(["other"])),
            (3, "kind", json!("build")),
            (4, "req", json!("^3")),
            (5, "uses_default_features", json!(true)),
            (6, "features", json!(["derive"])),
        ] {
            let mut changed = pkg.clone();
            changed["dependencies"][index][field] = value;
            assert!(dependencies(&changed).is_err(), "{field}");
        }
        let mut members = [PROTOCOL, FILESYSTEM, IMAGE, URI].map(|name|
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
            [IMAGE, URI, PACKAGE]
        );
        for name in [PROTOCOL, FILESYSTEM] {
            let mut dep = local(name);
            assert!(bound(&pkg, &dep));
            dep["features"] = json!(["other"]);
            assert!(!bound(&pkg, &dep));
        }
    }
}
