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
    Http,
    Client,
    Cache,
    AbsolutePaths,
    PathUtils,
    PathUris,
    PromptImage,
    PluginCommon,
    PluginUtils,
    ModelIds,
    ContextIds,
    Home,
    Install,
}

#[derive(Default)]
pub struct Library {
    pub content_protocol: Option<String>,
    pub name: String,
    pub namespace: String,
    pub exports: BTreeMap<String, usize>,
    pub items: Items,
    pub types: BTreeMap<String, String>,
    pub backend: Backend,
}
#[derive(Default)]
pub struct Resolved {
    pub functions: Imports,
    pub constants: BTreeMap<String, String>,
    pub types: BTreeMap<String, String>,
}
pub type Items = BTreeMap<String, (String, Option<usize>)>;
pub type Imports = BTreeMap<String, (String, usize)>;

pub fn order<'a>(
    packages: &[&'a Value],
    selected: Option<&str>,
    leaf: Option<&str>,
) -> Result<Vec<&'a Value>, String> {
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
        leaf: Option<&str>,
    ) -> Result<(), String> {
        if !seen.insert(string(p, "id")?.into()) {
            return Ok(());
        }
        if leaf.is_some_and(|name| p["name"] == name) {
            ordered.push(p);
            return Ok(());
        }
        for d in array(p, "dependencies")? {
            if super::agent_graph::bound(p, d)
                || super::git_discovery::bound(p, d)
                || super::message_history::bound(p, d)
                || super::oss_http::bound(p, d)
                || super::plugin::bound(p, d)
                || super::user_input::bound(p, d)
                || super::provider_services::bound(p, d)
                || super::http_package::bound(p, d)
                || super::native_ports::network_proxy::bound(p, d)
                || super::native_ports::codex_api::bound(p, d)
                || super::headers_helper::group_dep(p, d)
            {
                continue;
            }
            if super::context_ids::inline_protocol(p, d) {
                if p["name"] == super::content_support::PACKAGE
                    && let Some(owner) = dirs
                        .values()
                        .find(|q| q["name"] == super::fragments::PACKAGE)
                {
                    visit(owner, dirs, seen, ordered, leaf)?;
                }
                continue;
            }
            if d["kind"].is_null()
                && let Some(path) = d["path"].as_str()
                && let Some(dep) = dirs.get(Path::new(path))
            {
                visit(dep, dirs, seen, ordered, leaf)?;
            }
        }
        ordered.push(p);
        Ok(())
    }
    let mut seen = BTreeSet::new();
    let mut ordered = vec![];
    for p in packages {
        if selected.is_none_or(|s| p["name"] == s) {
            visit(p, &by_dir, &mut seen, &mut ordered, leaf)?;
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
) -> Result<Resolved, String> {
    let mut imports = Resolved::default();
    let mut missing = BTreeSet::new();
    let mut aliases = BTreeSet::new();
    let mut bind = |name: &str, lib: &Library| -> Result<(), String> {
        let alias = name.replace('-', "_");
        if !crate::ident(&alias) || !aliases.insert(alias.clone()) {
            return Err("invalid dependency alias".into());
        }
        for (name, (symbol, arity)) in &lib.items {
            let path = format!("{alias}::{name}");
            if let Some(n) = arity {
                imports.functions.insert(path, (symbol.clone(), *n));
            } else {
                imports.constants.insert(path, symbol.clone());
            }
        }
        for (name, blood_type) in &lib.types {
            imports
                .types
                .insert(format!("{alias}::{name}"), blood_type.clone());
        }
        for (f, arity) in &lib.exports {
            imports.functions.insert(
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

pub fn bind(
    file: &mut syn::File,
    imports: &mut Imports,
    mut constants: BTreeMap<String, String>,
) -> Result<(), String> {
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
            if let Some(value) = constants.get(&format!("{}::{from}", p.ident)).cloned() {
                if !crate::ident(&to.to_string())
                    || imports.contains_key(&to.to_string())
                    || constants.insert(to.to_string(), value).is_some()
                {
                    return Err("invalid or duplicate constant import".into());
                }
                continue;
            }
            let symbol = imports
                .get(&format!("{}::{from}", p.ident))
                .ok_or("missing public dependency function")?
                .clone();
            if !crate::ident(&to.to_string())
                || constants.contains_key(&to.to_string())
                || imports.insert(to.to_string(), symbol).is_some()
            {
                return Err("invalid or duplicate dependency import".into());
            }
        } else {
            kept.push(item)
        }
    }
    file.items = kept;
    super::selected_modules::bind_constants(file, &constants, imports)
}

// Keep the root API before flattening. A pub type in a private child module
// must not become importable from the crate root just because it was joined.
pub fn public_names(file: &syn::File) -> BTreeSet<String> {
    file.items
        .iter()
        .filter_map(|item| match item {
            Item::Struct(s) if matches!(s.vis, Visibility::Public(_)) => Some(s.ident.to_string()),
            Item::Enum(e) if matches!(e.vis, Visibility::Public(_)) => Some(e.ident.to_string()),
            Item::Use(u) if matches!(u.vis, Visibility::Public(_)) => {
                let mut tree = &u.tree;
                while let UseTree::Path(path) = tree {
                    tree = &path.tree
                }
                if let UseTree::Name(name) = tree {
                    Some(name.ident.to_string())
                } else {
                    None
                }
            }
            _ => None,
        })
        .collect()
}

// Only called by backends preserving record names. A reexport retains
// the declaring package's type, including through a renamed dependency.
pub fn export_types(
    file: &syn::File,
    namespace: &str,
    public: &BTreeSet<String>,
    imports: &BTreeMap<String, String>,
    out: &mut BTreeMap<String, String>,
) {
    for item in &file.items {
        let name = match item {
            Item::Struct(s) if matches!(s.vis, Visibility::Public(_)) => &s.ident,
            Item::Enum(e) if matches!(e.vis, Visibility::Public(_)) => &e.ident,
            Item::Use(u) if matches!(u.vis, Visibility::Public(_)) => {
                if let UseTree::Path(p) = &u.tree
                    && let UseTree::Name(n) = &*p.tree
                    && public.contains(&n.ident.to_string())
                    && let Some(origin) = imports.get(&format!("{}::{}", p.ident, n.ident))
                {
                    out.insert(n.ident.to_string(), origin.clone());
                }
                continue;
            }
            _ => continue,
        };
        if public.contains(&name.to_string()) {
            out.insert(name.to_string(), format!("{namespace}.{name}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn root_type_exports_preserve_identity_and_visibility() {
        let root = syn::parse_quote! {mod hidden; pub use hidden::Visible; pub use alias::Observer; use alias::Internal;};
        let flat = syn::parse_quote! {pub struct Visible; pub struct Nested; pub use alias::Observer; use alias::Internal;};
        let mut lib = Library {
            name: "timing".into(),
            namespace: "app.times".into(),
            ..Default::default()
        };
        let imports = BTreeMap::from([
            ("alias::Observer".into(), "app.paths.Observer".into()),
            ("alias::Internal".into(), "app.paths.Internal".into()),
        ]);
        export_types(
            &flat,
            "app.times",
            &public_names(&root),
            &imports,
            &mut lib.types,
        );
        let pkg = serde_json::json!({"dependencies":[{"path":"/timing","rename":"renamed","name":"timing","optional":false,"features":[]}]});
        let got = resolve(&pkg, &BTreeMap::from([("/timing".into(), lib)]), None).unwrap();
        assert_eq!(
            got.types,
            BTreeMap::from([
                ("renamed::Visible".into(), "app.times.Visible".into()),
                ("renamed::Observer".into(), "app.paths.Observer".into())
            ])
        );
    }
}
