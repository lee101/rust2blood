//! Shared optional Git-root probes. Bind only the ancestor lookup used in the
//! default constructor, not git-utils' command, workspace or trust operations.
use super::{array, context_ids, inside, links, string};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub const PACKAGE: &str = "codex-utils-git-discovery";
const GIT: &str = "codex-git-utils";
const PATHS: &str = "codex-utils-absolute-path";
const SOURCE: &str = include_str!("git_discovery/lib.rs.in");
const ROOT_LOOKUP: &str = include_str!("git_discovery/info.rs.in");
const EXPORT: &str = "mod info; pub use info::get_git_repo_root;";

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
    pkg["name"] == PACKAGE && d["name"] == GIT && local(d)
}

fn dependencies(pkg: &Value) -> Result<(&str, &str), String> {
    let entries = array(pkg, "dependencies")?;
    if entries.len() != 5 {
        return Err("unexpected Git discovery dependencies".into());
    }
    let dep = |name: &str| {
        entries
            .iter()
            .find(|d| d["name"] == name)
            .ok_or_else(|| format!("missing Git discovery dependency {name}"))
    };
    for (name, version, defaults, features) in [
        ("futures", "^0.3", false, &["std"][..]),
        ("tokio", "^1", true, &["sync"][..]),
        ("tracing", "^0.1.44", true, &[][..]),
    ] {
        let d = dep(name)?;
        if !plain(d, defaults, features)
            || d["req"] != version
            || d["source"] != "registry+https://github.com/rust-lang/crates.io-index"
            || !d["path"].is_null()
        {
            return Err(format!("unsupported Git discovery dependency {name}"));
        }
    }
    let git = dep(GIT)?;
    let paths = dep(PATHS)?;
    if !bound(pkg, git) || !local(paths) {
        return Err("unsupported Git discovery path dependencies".into());
    }
    Ok((string(git, "path")?, string(paths, "path")?))
}

fn check(target: &Target, source: &str, expected: &str, complete: bool) -> Result<(), String> {
    let mut file = context_ids::parse(source)?;
    target.resolve(&mut file)?;
    if complete {
        if file.into_token_stream().to_string()
            != context_ids::parse(expected)?
                .into_token_stream()
                .to_string()
        {
            return Err("unsupported Git discovery implementation".into());
        }
    } else {
        context_ids::require(&file, expected).map_err(|_| "unsupported Git root lookup")?;
    }
    Ok(())
}

fn library<'a>(root: &Path, pkg: &'a Value) -> Result<&'a Path, String> {
    let dir = Path::new(string(pkg, "manifest_path")?)
        .parent()
        .ok_or("missing package directory")?;
    let [lib] = array(pkg, "targets")? else {
        return Err("expected one library for Git discovery".into());
    };
    if lib["kind"] != serde_json::json!(["lib"])
        || lib["name"] != string(pkg, "name")?.replace('-', "_")
        || inside(root, string(lib, "src_path")?)? != dir.join("src/lib.rs")
        || inside(root, string(pkg, "manifest_path")?)? != dir.join("Cargo.toml")
    {
        return Err("unexpected Git discovery library target".into());
    }
    Ok(dir)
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
        return Err("Git discovery requires a Linux target".into());
    }
    let (git_path, paths) = dependencies(pkg)?;
    let abs = libs
        .get(paths)
        .filter(|lib| {
            lib.backend == links::Backend::AbsolutePaths && lib.name == "codex_utils_absolute_path"
        })
        .ok_or("missing translated absolute paths for Git discovery")?;
    let git = members
        .iter()
        .find(|p| p["name"] == GIT)
        .ok_or("missing codex-git-utils workspace member")?;
    let dir = library(root, pkg)?;
    let utils = library(root, git)?;
    if utils != Path::new(git_path) {
        return Err("wrong codex-git-utils dependency path".into());
    }
    for (base, name, expected, complete) in [
        (dir, "src/lib.rs", SOURCE, true),
        (utils, "src/lib.rs", EXPORT, false),
        (utils, "src/info.rs", ROOT_LOOKUP, false),
    ] {
        let path = base.join(name);
        if inside(base, path.to_str().ok_or("non-UTF8 Git discovery path")?)? != path {
            return Err("unexpected Git discovery module path".into());
        }
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        check(target, &text, expected, complete)?;
    }
    let body = include_str!("git_discovery.blood").replace("@PATH@", &abs.namespace);
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn linux() -> Target {
        Target::parse(
            "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap()
    }

    #[test]
    fn rejects_foreign_targets_before_source_selection() {
        let mac = Target::parse(
            "unix\ntarget_os=\"macos\"\ntarget_arch=\"aarch64\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        let err = translate(
            Path::new("."),
            "demo",
            &mac,
            &Value::Null,
            &[],
            &BTreeMap::new(),
        )
        .unwrap_err();
        assert!(err.contains("Linux target"));
    }

    #[test]
    fn rejects_probe_or_ancestor_drift() {
        let target = linux();
        check(
            &target,
            &format!("{SOURCE}\n#[cfg(test)] mod tests;"),
            SOURCE,
            true,
        )
        .unwrap();
        check(
            &target,
            &format!("{ROOT_LOOKUP}\nfn other() {{}}"),
            ROOT_LOOKUP,
            false,
        )
        .unwrap();
        for (source, from, to, complete) in [
            (SOURCE, "usize = 8", "usize = 9", true),
            (SOURCE, ".remove(&self.cwd)", ".clear()", true),
            (SOURCE, "drop(probe);", "", true),
            (ROOT_LOOKUP, "base_dir.parent()?", "base_dir", false),
            (ROOT_LOOKUP, "\"HEAD\"", "\"config\"", false),
            (EXPORT, "pub use", "use", false),
            (
                EXPORT,
                "mod info;",
                "#[path = \"other.rs\"] mod info;",
                false,
            ),
        ] {
            assert!(
                check(&target, &source.replace(from, to), source, complete).is_err(),
                "{from}"
            );
        }
    }

    #[test]
    fn projects_only_the_declared_git_dependency() {
        let local = |name: &str, path: &str| {
            json!({"name":name, "req":"*", "optional":false,
            "uses_default_features":true, "features":[], "path":path })
        };
        let registry = |name: &str, req: &str, defaults: bool, features: &[&str]| {
            json!({
                "name":name,"req":req,"optional":false,"uses_default_features":defaults,"features":features,
                "source":"registry+https://github.com/rust-lang/crates.io-index"
            })
        };
        let pkg = json!({"name":PACKAGE,"id":"probes","manifest_path":"/probes/Cargo.toml","dependencies":[
            local(GIT, "/git"), local(PATHS,"/paths"), registry("futures","^0.3",false,&["std"]),
            registry("tokio","^1",true,&["sync"]), registry("tracing","^0.1.44",true,&[]),
        ]});
        assert_eq!(dependencies(&pkg).unwrap(), ("/git", "/paths"));
        let git =
            json!({"name":GIT,"id":"git","manifest_path":"/git/Cargo.toml","dependencies":[]});
        let paths = json!({"name":PATHS,"id":"paths","manifest_path":"/paths/Cargo.toml","dependencies":[]});
        let order = links::order(&[&pkg, &git, &paths], Some(PACKAGE), None).unwrap();
        assert_eq!(order, [&paths, &pkg]);
        for (index, field, value) in [
            (0, "rename", json!("other")),
            (1, "optional", json!(true)),
            (2, "uses_default_features", json!(true)),
            (3, "features", json!(["full"])),
            (4, "req", json!("^0.2")),
        ] {
            let mut changed = pkg.clone();
            changed["dependencies"][index][field] = value;
            assert!(dependencies(&changed).is_err(), "{field}");
        }
    }
}
