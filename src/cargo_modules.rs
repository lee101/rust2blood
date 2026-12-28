//! Explicit, executable-only linking of self-contained out-of-line modules.
//! Validate the actual crate root and translate each module in isolation.
//! This cannot produce a library artifact or affect workspace coverage.
use super::{array, inside, links, string};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use syn::{File, Item, UseTree, Visibility, visit_mut::VisitMut};

fn read(path: &Path, target: &crate::target::Target) -> Result<File, String> {
    let mut file = syn::parse_file(&fs::read_to_string(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    target.resolve(&mut file)?;
    if file.attrs.iter().any(|a| !a.path().is_ident("doc")) {
        return Err("unsupported crate or module attribute".into());
    }
    Ok(file)
}

// Keep the source and exported names separate. An alias does not also
// expose the original item from the private module.
fn reexports(root: &File, module: &str) -> Result<BTreeMap<String, String>, String> {
    let mut names = BTreeMap::new();
    for item in &root.items {
        let Item::Use(u) = item else { continue };
        if !matches!(u.vis, Visibility::Public(_)) {
            continue;
        }
        let mut tree = &u.tree;
        if let UseTree::Path(p) = tree
            && p.ident == "crate"
        {
            tree = &p.tree
        }
        let UseTree::Path(p) = tree else { continue };
        if p.ident != module {
            continue;
        }
        if u.leading_colon.is_some() || u.attrs.iter().any(|a| !a.path().is_ident("doc")) {
            return Err("unsupported reexport attributes".into());
        }
        let (from, to) = match &*p.tree {
            UseTree::Name(n) => (&n.ident, &n.ident),
            UseTree::Rename(r) => (&r.ident, &r.rename),
            _ => return Err(format!("expected explicit reexport from {module}")),
        };
        if !crate::ident(&to.to_string())
            || names.insert(to.to_string(), from.to_string()).is_some()
        {
            return Err("invalid or duplicate module reexport".into());
        }
    }
    if names.is_empty() {
        return Err(format!("no public reexports from {module}"));
    }
    Ok(names)
}

pub fn compile(
    root: &Path,
    pkg: &Value,
    ns: &str,
    target: &crate::target::Target,
    modules: &str,
) -> Result<(String, Option<links::Library>), String> {
    let manifest = inside(root, string(pkg, "manifest_path")?)?;
    let dir = manifest.parent().ok_or("missing manifest directory")?;
    let units = array(pkg, "targets")?;
    let mut libraries = units.iter().filter(|t| t["kind"][0] == "lib");
    let unit = libraries.next().ok_or("expected library target")?;
    if libraries.next().is_some()
        || units.iter().any(|t| t["kind"][0] == "custom-build")
        || pkg["links"].is_string()
    {
        return Err(
            "module linking requires one ordinary library without a build script or native links"
                .into(),
        );
    }
    let path = inside(dir, string(unit, "src_path")?)?;
    let parent = path.parent().ok_or("missing library directory")?;
    let root = read(&path, target)?;
    if root
        .items
        .iter()
        .any(|item| matches!(item, Item::Macro(_) | Item::ExternCrate(_)))
    {
        return Err("unsupported crate root macro or extern crate in module selection".into());
    }
    let mut lib = links::Library {
        name: string(unit, "name")?.into(),
        namespace: ns.into(),
        ..Default::default()
    };
    let mut code = String::new();
    let mut seen = BTreeSet::new();
    for module in modules.split(',') {
        if !crate::ident(module) || !seen.insert(module) {
            return Err("invalid or duplicate module name".into());
        }
        let mut matches = root.items.iter().filter_map(|i| match i {
            Item::Mod(m) if m.ident == module => Some(m),
            _ => None,
        });
        let m = matches
            .next()
            .ok_or_else(|| format!("missing module {module}"))?;
        if matches.next().is_some()
            || m.content.is_some()
            || m.attrs.iter().any(|a| !a.path().is_ident("doc"))
        {
            return Err(format!("ambiguous or redirected module {module}"));
        }
        let aliases = reexports(&root, module)?;
        let flat = parent.join(format!("{module}.rs"));
        let nested = parent.join(module).join("mod.rs");
        if flat.exists() == nested.exists() {
            return Err(format!("missing or duplicate source for {module}"));
        }
        let source = if flat.exists() { flat } else { nested };
        let file = read(
            &inside(dir, source.to_str().ok_or("invalid module path")?)?,
            target,
        )?;
        let child = format!("{ns}.m_{module}");
        let mut defs = BTreeMap::new();
        for item in &file.items {
            let (id, vis, arity) = match item {
                Item::Fn(f) => (&f.sig.ident, &f.vis, Some(f.sig.inputs.len())),
                Item::Const(c) => (&c.ident, &c.vis, None),
                _ => {
                    return Err(format!(
                        "{module} is not a self-contained function/constant module"
                    ));
                }
            };
            if !crate::ident(&id.to_string()) || defs.insert(id.to_string(), (vis, arity)).is_some()
            {
                return Err("duplicate or invalid module definition".into());
            }
        }
        if defs.iter().any(|(name, (_, arity))| {
            arity.is_none() && defs.contains_key(&format!("rust_const_{name}"))
        }) {
            return Err("duplicate constant accessor".into());
        }
        let body = rust2blood::translate_module(&file, &child)?;
        for (alias, source) in aliases {
            let Some((Visibility::Public(_), arity)) = defs.get(&source) else {
                return Err(format!("missing public {module}::{source}"));
            };
            let name = if arity.is_some() {
                source
            } else {
                format!("rust_const_{source}")
            };
            if !body.contains(&format!("\npub fn {name}("))
                || lib
                    .items
                    .insert(alias, (format!("{child}.{name}"), *arity))
                    .is_some()
            {
                return Err(format!("missing or ambiguous translated export {name}"));
            }
        }
        code.push_str(&body);
        code.push('\n');
    }
    Ok((code, Some(lib)))
}

// Constants are Blood accessors, not callable Rust functions. Rewrite only
// value paths. Never allow an imported name to capture a local binding.
pub fn bind_constants(
    file: &mut File,
    names: &BTreeMap<String, String>,
    imports: &mut links::Imports,
) -> Result<(), String> {
    if names.is_empty() {
        return Ok(());
    }
    struct Rewrite<'a> {
        names: &'a BTreeMap<String, String>,
        imports: &'a mut links::Imports,
        invalid: bool,
    }
    impl VisitMut for Rewrite<'_> {
        fn visit_ident_mut(&mut self, id: &mut syn::Ident) {
            if id.to_string().starts_with("r2bLinkedConst") {
                self.invalid = true
            }
        }
        fn visit_pat_ident_mut(&mut self, p: &mut syn::PatIdent) {
            if self.names.contains_key(&p.ident.to_string()) {
                self.invalid = true
            }
            syn::visit_mut::visit_pat_ident_mut(self, p)
        }
        fn visit_expr_mut(&mut self, e: &mut syn::Expr) {
            if let syn::Expr::Path(p) = e
                && p.qself.is_none()
                && p.path.leading_colon.is_none()
                && p.attrs.is_empty()
                && p.path.segments.iter().all(|s| s.arguments.is_empty())
            {
                let key = p
                    .path
                    .segments
                    .iter()
                    .map(|s| s.ident.to_string())
                    .collect::<Vec<_>>()
                    .join("::");
                if let Some(symbol) = self.names.get(&key) {
                    let id = quote::format_ident!("r2bLinkedConst{}", self.imports.len());
                    if self
                        .imports
                        .insert(id.to_string(), (symbol.clone(), 0))
                        .is_some()
                    {
                        self.invalid = true
                    }
                    *e = syn::parse_quote!(#id());
                    return;
                }
            }
            syn::visit_mut::visit_expr_mut(self, e)
        }
    }
    let mut pass = Rewrite {
        names,
        imports,
        invalid: false,
    };
    pass.visit_file_mut(file);
    if pass.invalid {
        return Err("shadowed constant or reserved import name".into());
    }
    Ok(())
}

// Root constants use the same accessors as the standalone module and
// resource translators. Only expose an accessor that was actually emitted.
pub fn constants(
    file: &File,
    ns: &str,
    items: &mut links::Items,
    code: &str,
    resources: bool,
) -> Result<(), String> {
    let mut symbols: BTreeSet<_> = file
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(f) => Some(f.sig.ident.to_string()),
            _ => None,
        })
        .collect();
    for item in &file.items {
        let Item::Const(c) = item else { continue };
        let name = c.ident.to_string();
        let symbol = if resources {
            name.to_ascii_lowercase()
        } else {
            format!("rust_const_{name}")
        };
        if !symbols.insert(symbol.clone()) {
            return Err("duplicate constant accessor".into());
        }
        if !matches!(c.vis, Visibility::Public(_)) {
            continue;
        }
        if !crate::ident(&name)
            || !code
                .lines()
                .any(|line| line.starts_with(&format!("pub fn {symbol}() -> ")))
        {
            return Err(format!("unsupported exported constant {name}"));
        }
        items.insert(name, (format!("{ns}.{symbol}"), None));
    }
    Ok(())
}
