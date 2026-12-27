//! Join one Cargo library's production modules before lowering. The Blood
//! module has a flat symbol table, so reject collisions and unresolved imports.
use crate::target::Target;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use syn::{Item, UseTree};

type Key = Vec<String>;
struct Graph<'a> {
    root: &'a Path,
    local_children: bool,
    external: &'a BTreeMap<String, String>,
    imported_types: BTreeMap<Key, String>,
    target: &'a Target,
    files: BTreeSet<PathBuf>,
    modules: BTreeSet<Key>,
    symbols: BTreeMap<String, Key>,
    imports: BTreeMap<Key, Key>,
    items: Vec<Item>,
}

fn use_path(tree: &UseTree, path: &mut Key) -> Result<(), String> {
    match tree {
        UseTree::Name(n) => path.push(n.ident.to_string()),
        UseTree::Path(p) => {
            path.push(p.ident.to_string());
            use_path(&p.tree, path)?
        }
        _ => return Err("grouped, renamed or wildcard import".into()),
    }
    Ok(())
}
impl Graph<'_> {
    fn expand(&mut self, mut file: syn::File, dir: &Path, scope: Key) -> Result<(), String> {
        if scope.len() > 64 || !self.modules.insert(scope.clone()) {
            return Err("recursive or duplicate module".into());
        }
        self.target.resolve(&mut file)?;
        if file.attrs.iter().any(|a| {
            !["doc", "allow", "warn", "deny", "forbid"]
                .iter()
                .any(|n| a.path().is_ident(n))
        }) {
            return Err("unsupported module attribute".into());
        }
        // A bare first component can refer to a sibling declaration in
        // this module, including a child declared after the use item.
        let children: BTreeSet<_> = file
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Mod(m) => Some(m.ident.to_string()),
                _ => None,
            })
            .collect();
        for item in file.items {
            let name = match &item {
                Item::Mod(m) => {
                    let n = m.ident.to_string();
                    if !super::ident(&n)
                        || m.unsafety.is_some()
                        || m.attrs
                            .iter()
                            .any(|a| !a.path().is_ident("doc") && !a.path().is_ident("allow"))
                    {
                        return Err(format!("unsupported module {n}"));
                    }
                    let child_dir = dir.join(&n);
                    let mut path = scope.clone();
                    path.push(n.clone());
                    let child = if let Some((_, items)) = &m.content {
                        syn::File {
                            attrs: vec![],
                            shebang: None,
                            items: items.clone(),
                        }
                    } else {
                        let flat = dir.join(format!("{n}.rs"));
                        let nested = child_dir.join("mod.rs");
                        let src = match (flat.is_file(), nested.is_file()) {
                            (true, false) => flat,
                            (false, true) => nested,
                            _ => {
                                return Err(format!(
                                    "missing or ambiguous module {}",
                                    path.join("::")
                                ));
                            }
                        }
                        .canonicalize()
                        .map_err(|e| e.to_string())?;
                        if !src.starts_with(self.root) || !self.files.insert(src.clone()) {
                            return Err("module outside package or duplicate source".into());
                        }
                        syn::parse_file(&fs::read_to_string(src).map_err(|e| e.to_string())?)
                            .map_err(|e| e.to_string())?
                    };
                    self.expand(child, &child_dir, path)?;
                    continue;
                }
                Item::Use(u) if matches!(&u.tree,UseTree::Path(p) if p.ident!="std"&&p.ident!="core"&&p.ident!="alloc") =>
                {
                    if u.leading_colon.is_some()
                        || u.attrs.iter().any(|a| !a.path().is_ident("doc"))
                    {
                        return Err("unsupported import".into());
                    }
                    let mut path = vec![];
                    use_path(&u.tree, &mut path)?;
                    let mut local = scope.clone();
                    local.push(path.last().unwrap().clone());
                    if !children.contains(&path[0])
                        && let Some(qualified) = self.external.get(&path.join("::"))
                    {
                        if self
                            .imported_types
                            .insert(local, qualified.clone())
                            .is_some()
                        {
                            return Err("duplicate imported type".into());
                        }
                        // Retain the import for the backend to check visibility and bind the type.
                        self.items.push(item);
                        continue;
                    }
                    let mut dest = match path[0].as_str() {
                        "crate" => {
                            path.remove(0);
                            vec![]
                        }
                        "self" => {
                            path.remove(0);
                            scope.clone()
                        }
                        "super" => {
                            let mut base = scope.clone();
                            while path.first().is_some_and(|s| s == "super") {
                                base.pop().ok_or("super outside crate")?;
                                path.remove(0);
                            }
                            base
                        }
                        first if self.local_children && children.contains(first) => scope.clone(),
                        _ => vec![],
                    };
                    dest.extend(path);
                    if self.imports.insert(local, dest).is_some() {
                        return Err("duplicate local import".into());
                    }
                    continue;
                }
                Item::Fn(f) => Some(&f.sig.ident),
                Item::Struct(s) => Some(&s.ident),
                Item::Enum(e) => Some(&e.ident),
                Item::Const(c) => Some(&c.ident),
                Item::Trait(t) => Some(&t.ident),
                Item::Type(t) => Some(&t.ident),
                _ => None,
            };
            if let Some(n) = name {
                let mut key = scope.clone();
                key.push(n.to_string());
                if self.symbols.insert(n.to_string(), key).is_some() {
                    return Err(format!("module symbol collision {n}"));
                }
            }
            self.items.push(item)
        }
        Ok(())
    }
    fn validate(&self) -> Result<(), String> {
        for local in self.imported_types.keys() {
            if self.imports.contains_key(local) || self.symbols.contains_key(local.last().unwrap())
            {
                return Err("conflicting imported type".into());
            }
        }
        for local in self.imports.keys() {
            let mut seen = BTreeSet::new();
            let mut next = local;
            while let Some(dest) = self.imports.get(next) {
                if !seen.insert(next) {
                    return Err("cyclic re-export".into());
                }
                next = dest
            }
            if self.imported_types.contains_key(next) {
                continue;
            }
            let declaration = self
                .symbols
                .get(local.last().unwrap())
                .ok_or_else(|| format!("unknown imported name {}", local.join("::")))?;
            if next != declaration {
                return Err(format!("unresolved import {}", next.join("::")));
            }
        }
        Ok(())
    }
}

pub fn join(
    file: syn::File,
    src: &Path,
    root: &Path,
    target: &Target,
    edition: &str,
    external: &BTreeMap<String, String>,
) -> Result<syn::File, String> {
    let mut graph = Graph {
        external,
        imported_types: BTreeMap::new(),
        local_children: matches!(edition, "2018" | "2021" | "2024"),
        root,
        target,
        files: BTreeSet::from([src.to_owned()]),
        modules: BTreeSet::new(),
        symbols: BTreeMap::new(),
        imports: BTreeMap::new(),
        items: vec![],
    };
    graph.expand(file, src.parent().ok_or("no module directory")?, vec![])?;
    graph.validate()?;
    Ok(syn::File {
        attrs: vec![],
        shebang: None,
        items: graph.items,
    })
}
