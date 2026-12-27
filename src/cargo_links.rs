//! Resolve plain workspace path dependencies from Cargo metadata. Registry and
//! build-script dependencies remain the responsibility of explicit bindings.
use super::{array, string};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use syn::{Item, UseTree, Visibility};

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Backend {
    #[default]
    Generic,
    AbsolutePaths,
    Home,
    Install,
}

#[derive(Default)]
pub struct Library {
    pub name: String,
    pub namespace: String,
    pub exports: BTreeMap<String, usize>,
    pub backend: Backend,
}
pub type Imports = BTreeMap<String, (String, usize)>;

pub fn order<'a>(packages: &[&'a Value], selected: Option<&str>) -> Result<Vec<&'a Value>, String> {
    let mut by_dir = BTreeMap::new();
    for p in packages {
        let dir = Path::new(string(p, "manifest_path")?)
            .parent()
            .ok_or("missing package root")?;
        by_dir.insert(dir, *p);
    }
    fn visit<'a>(
        p: &'a Value,
        dirs: &BTreeMap<&Path, &'a Value>,
        seen: &mut BTreeSet<String>,
        ordered: &mut Vec<&'a Value>,
    ) -> Result<(), String> {
        if !seen.insert(string(p, "id")?.into()) {
            return Ok(());
        }
        for d in array(p, "dependencies")? {
            if d["kind"].is_null()
                && let Some(path) = d["path"].as_str()
                && let Some(dep) = dirs.get(Path::new(path))
            {
                visit(dep, dirs, seen, ordered)?;
            }
        }
        ordered.push(p);
        Ok(())
    }
    let mut seen = BTreeSet::new();
    let mut ordered = vec![];
    for p in packages {
        if selected.is_none_or(|s| p["name"] == s) {
            visit(p, &by_dir, &mut seen, &mut ordered)?;
        }
    }
    if ordered.is_empty() {
        return Err("unknown package".into());
    }
    Ok(ordered)
}

pub fn resolve(
    pkg: &Value,
    libs: &BTreeMap<String, Library>,
    own: Option<&Library>,
) -> Result<Imports, String> {
    let mut imports = Imports::new();
    let mut missing = BTreeSet::new();
    let mut aliases = BTreeSet::new();
    let mut bind = |name: &str, lib: &Library| -> Result<(), String> {
        let alias = name.replace('-', "_");
        if !crate::ident(&alias) || !aliases.insert(alias.clone()) {
            return Err("invalid dependency alias".into());
        }
        for (f, arity) in &lib.exports {
            imports.insert(
                format!("{alias}::{f}"),
                (format!("{}.{f}", lib.namespace), *arity),
            );
        }
        Ok(())
    };
    if let Some(lib) = own {
        bind(&lib.name, lib)?;
    }
    for d in array(pkg, "dependencies")?
        .iter()
        .filter(|d| d["kind"] != "dev")
    {
        let name = string(d, "name")?;
        let Some(lib) = d["path"].as_str().and_then(|p| libs.get(p)).filter(|_| {
            d["kind"].is_null()
                && d["target"].is_null()
                && d["optional"] == false
                && d["features"].as_array().is_some_and(Vec::is_empty)
        }) else {
            missing.insert(name);
            continue;
        };
        bind(d["rename"].as_str().unwrap_or(&lib.name), lib)?;
    }
    if !missing.is_empty() {
        return Err(format!(
            "unresolved dependencies: {}",
            missing.into_iter().collect::<Vec<_>>().join(",")
        ));
    }
    Ok(imports)
}

pub fn bind(file: &mut syn::File, imports: &mut Imports) -> Result<(), String> {
    let mut kept = vec![];
    for item in file.items.drain(..) {
        if let Item::Use(u) = &item
            && let UseTree::Path(p) = &u.tree
            && p.ident != "std"
        {
            if !matches!(u.vis, Visibility::Inherited)
                || !u.attrs.is_empty()
                || u.leading_colon.is_some()
            {
                return Err("unsupported cross-package reexport".into());
            }
            let (from, to) = match &*p.tree {
                UseTree::Name(n) => (&n.ident, &n.ident),
                UseTree::Rename(n) => (&n.ident, &n.rename),
                _ => return Err("unsupported dependency import".into()),
            };
            let symbol = imports
                .get(&format!("{}::{from}", p.ident))
                .ok_or("missing public dependency function")?
                .clone();
            if !crate::ident(&to.to_string()) || imports.insert(to.to_string(), symbol).is_some() {
                return Err("invalid or duplicate dependency import".into());
            }
        } else {
            kept.push(item)
        }
    }
    file.items = kept;
    Ok(())
}
