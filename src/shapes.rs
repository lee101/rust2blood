//! Generate owned data declarations. No serde or ABI compatibility is inferred.
use std::collections::{BTreeMap, BTreeSet};
use syn::ext::IdentExt;
use syn::{Attribute, Fields, GenericArgument, Item, PathArguments, Type};

fn conditional(attrs: &[Attribute]) -> bool {
    attrs
        .iter()
        .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
}
fn plain(n: &syn::Ident) -> String {
    n.unraw().to_string()
}
fn lifetime_only(g: &syn::Generics) -> bool {
    g.params
        .iter()
        .all(|p| matches!(p, syn::GenericParam::Lifetime(_)))
        && g.where_clause.is_none()
}
fn lower(t: &Type, known: &BTreeMap<String, String>) -> Option<String> {
    match t {
        Type::Reference(r) if r.mutability.is_none() => match &*r.elem {
            Type::Path(p) if p.path.is_ident("str") => Some("str".into()),
            Type::Slice(sl) => Some(format!("Vec<{}>", lower(&sl.elem, known)?)),
            other => lower(other, known),
        },
        Type::Tuple(t) if t.elems.len() != 1 => Some(format!(
            "({})",
            t.elems
                .iter()
                .map(|x| lower(x, known))
                .collect::<Option<Vec<_>>>()?
                .join(", ")
        )),
        Type::Array(a) => {
            let syn::Expr::Lit(len) = &a.len else {
                return None;
            };
            let syn::Lit::Int(n) = &len.lit else {
                return None;
            };
            let n = n.base10_parse::<u64>().ok()?;
            if !(1..=4096).contains(&n) {
                return None;
            }
            Some(format!("[{}; {n}]", lower(&a.elem, known)?))
        }
        Type::Path(p) if p.qself.is_none() && p.path.segments.len() == 1 => {
            let part = p.path.segments.first()?;
            let n = plain(&part.ident);
            match &part.arguments {
                PathArguments::None => match n.as_str() {
                    "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64" | "bool"
                    | "f32" | "f64" => Some(n),
                    "char" => Some("u32".into()),
                    "usize" => Some("u64".into()),
                    "isize" => Some("i64".into()),
                    "String" => Some("str".into()),
                    _ => known.get(&n).cloned(),
                },
                PathArguments::AngleBracketed(a)
                    if a.args
                        .iter()
                        .all(|a| matches!(a, GenericArgument::Lifetime(_))) =>
                {
                    known.get(&n).cloned()
                }
                PathArguments::AngleBracketed(a)
                    if n == "Cow"
                        && a.args.len() == 2
                        && matches!(&a.args[0], GenericArgument::Lifetime(_))
                        && matches!(&a.args[1],GenericArgument::Type(Type::Path(p)) if p.path.is_ident("str")) =>
                {
                    Some("str".into())
                }
                PathArguments::AngleBracketed(a)
                    if matches!(
                        n.as_str(),
                        "Vec" | "Option" | "Box" | "Result" | "HashMap" | "HashSet"
                    ) =>
                {
                    let count = if n == "Result" || n == "HashMap" {
                        2
                    } else {
                        1
                    };
                    if a.args.len() != count {
                        return None;
                    }
                    let args = a
                        .args
                        .iter()
                        .map(|arg| {
                            if let GenericArgument::Type(t) = arg {
                                lower(t, known)
                            } else {
                                None
                            }
                        })
                        .collect::<Option<Vec<_>>>()?;
                    let ty = match n.as_str() {
                        "HashMap" => "std.Map",
                        "HashSet" => "std.Set",
                        x => x,
                    };
                    Some(format!("{ty}<{}>", args.join(", ")))
                }
                _ => None,
            }
        }
        _ => None,
    }
}
fn fields(f: &Fields, known: &BTreeMap<String, String>, vis: &str) -> Option<String> {
    let mut parts = vec![];
    for (i, field) in f.iter().enumerate() {
        if conditional(&field.attrs) {
            return None;
        }
        let name = field
            .ident
            .as_ref()
            .map(plain)
            .unwrap_or_else(|| i.to_string());
        parts.push(format!("{vis}f_{name}: {}", lower(&field.ty, known)?));
    }
    Some(parts.join(", "))
}
fn declaration(item: &Item, known: &BTreeMap<String, String>) -> Option<String> {
    match item {
        Item::Struct(s) if lifetime_only(&s.generics) && !conditional(&s.attrs) => Some(format!(
            "pub struct Rust{} {{ {} }}",
            plain(&s.ident),
            fields(&s.fields, known, "pub ")?
        )),
        Item::Enum(e)
            if lifetime_only(&e.generics) && !conditional(&e.attrs) && !e.variants.is_empty() =>
        {
            let mut parts = vec![];
            for v in &e.variants {
                if conditional(&v.attrs) || v.discriminant.is_some() {
                    return None;
                }
                let mut value = format!("V{}", plain(&v.ident));
                if !v.fields.is_empty() {
                    value.push_str(&format!(" {{ {} }}", fields(&v.fields, known, "")?))
                }
                parts.push(value)
            }
            Some(format!(
                "pub enum Rust{} {{ {} }}",
                plain(&e.ident),
                parts.join(", ")
            ))
        }
        _ => None,
    }
}
// Retain only declarations, not function bodies. Module lookup follows
// unambiguous conventional mod.rs / module.rs edges rooted at src/lib.rs.
#[derive(Default)]
pub struct Workspace {
    files: BTreeMap<String, Unit>,
}
#[derive(Default)]
struct Unit {
    ns: String,
    types: BTreeMap<String, Item>,
    ambiguous: BTreeSet<String>,
    imports: BTreeMap<String, Vec<String>>,
    children: BTreeSet<String>,
}
fn imports(tree: &syn::UseTree, prefix: &mut Vec<String>, out: &mut BTreeMap<String, Vec<String>>) {
    use syn::UseTree::*;
    match tree {
        Path(p) => {
            prefix.push(plain(&p.ident));
            imports(&p.tree, prefix, out);
            prefix.pop();
        }
        Group(g) => {
            for item in &g.items {
                imports(item, prefix, out)
            }
        }
        Glob(_) => {}
        Name(_) | Rename(_) => {
            let (name, key) = match tree {
                Name(n) => (plain(&n.ident), plain(&n.ident)),
                Rename(r) => (plain(&r.ident), plain(&r.rename)),
                _ => unreachable!(),
            };
            let mut path = prefix.clone();
            path.push(name);
            out.entry(key).and_modify(|v| v.clear()).or_insert(path);
        }
    }
}
impl Workspace {
    pub fn add(&mut self, file: &str, ns: &str, items: &[Item]) {
        let mut u = Unit {
            ns: ns.into(),
            ..Unit::default()
        };
        for item in items {
            let id = match item {
                Item::Struct(s) => plain(&s.ident),
                Item::Enum(e) => plain(&e.ident),
                Item::Use(i) if !conditional(&i.attrs) && i.leading_colon.is_none() => {
                    imports(&i.tree, &mut Vec::new(), &mut u.imports);
                    continue;
                }
                Item::Mod(m)
                    if !conditional(&m.attrs)
                        && !m.attrs.iter().any(|a| a.path().is_ident("path")) =>
                {
                    let id = plain(&m.ident);
                    u.children.insert(id.clone());
                    if let Some((_, body)) = &m.content {
                        self.add(&format!("{file}::{id}"), &format!("{ns}.m_{id}"), body);
                    }
                    continue;
                }
                _ => continue,
            };
            if u.types.insert(id.clone(), item.clone()).is_some() {
                u.ambiguous.insert(id);
            }
        }
        self.files.insert(file.into(), u);
    }
    fn paths(&self) -> BTreeMap<Vec<String>, String> {
        let mut paths = BTreeMap::new();
        let mut todo = vec![];
        for f in self
            .files
            .keys()
            .filter(|f| *f == "src/lib.rs" || f.ends_with("/src/lib.rs"))
        {
            todo.push((
                vec![f.clone()],
                f.clone(),
                f.trim_end_matches("/lib.rs").to_owned(),
            ));
        }
        while let Some((path, file, dir)) = todo.pop() {
            if paths.insert(path.clone(), file.clone()).is_some() {
                continue;
            }
            for child in &self.files[&file].children {
                let base = format!("{dir}/{child}");
                let choices = [
                    format!("{file}::{child}"),
                    format!("{base}.rs"),
                    format!("{base}/mod.rs"),
                ];
                let mut found = choices.iter().filter(|f| self.files.contains_key(*f));
                if let Some(name) = found.next()
                    && found.next().is_none()
                {
                    let mut p = path.clone();
                    p.push(child.clone());
                    todo.push((p, name.clone(), base));
                }
            }
        }
        paths
    }
    pub fn emit(self, out: &mut String, skipped: &mut Vec<String>) -> usize {
        let paths = self.paths();
        let mut bindings = BTreeMap::<String, Vec<(String, String, String)>>::new();
        for (path, file) in &paths {
            for (alias, segments) in &self.files[file].imports {
                let mut parts = segments.as_slice();
                let mut location = path.clone();
                match parts.first().map(String::as_str) {
                    Some("crate") => {
                        location.truncate(1);
                        parts = &parts[1..];
                    }
                    Some("super") => {
                        while parts.first().is_some_and(|v| v == "super") {
                            location.pop();
                            parts = &parts[1..];
                        }
                    }
                    Some("self") => parts = &parts[1..],
                    Some(n) if self.files[file].children.contains(n) => {}
                    _ => continue,
                }
                if location.is_empty() {
                    continue;
                }
                let Some((name, modules)) = parts.split_last() else {
                    continue;
                };
                location.extend_from_slice(modules);
                if let Some(origin) = paths.get(&location) {
                    bindings.entry(file.clone()).or_default().push((
                        alias.clone(),
                        origin.clone(),
                        name.clone(),
                    ));
                }
            }
        }
        let mut known: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        let mut emitted = BTreeMap::<String, BTreeMap<String, String>>::new();
        loop {
            let mut changed = false;
            for (file, u) in &self.files {
                let mut available = known.get(file).cloned().unwrap_or_default();
                if let Some(imports) = bindings.get(file) {
                    for (alias, origin, name) in imports {
                        if u.types.contains_key(alias) {
                            continue;
                        }
                        if let Some(v) = known.get(origin).and_then(|m| m.get(name)) {
                            available.insert(alias.clone(), v.clone());
                        }
                    }
                }
                let defs = emitted.entry(file.clone()).or_default();
                for (id, item) in &u.types {
                    if !u.ambiguous.contains(id)
                        && !defs.contains_key(id)
                        && let Some(def) = declaration(item, &available)
                    {
                        defs.insert(id.clone(), def);
                        available.insert(id.clone(), format!("{}.Rust{id}", u.ns));
                        changed = true;
                    }
                }
                let previous = known.entry(file.clone()).or_default();
                if *previous != available {
                    *previous = available;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut count = 0;
        for (file, u) in &self.files {
            let defs = &emitted[file];
            for name in u.types.keys().filter(|n| !defs.contains_key(*n)) {
                skipped.push(format!("{}.{name}", u.ns));
            }
            if !defs.is_empty() {
                out.push_str(&format!("\nnamespace {}\n\n", u.ns));
                for def in defs.values() {
                    out.push_str(def);
                    out.push('\n');
                }
                count += defs.len()
            }
        }
        count
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_dependencies_and_rejects_unknown_layouts() {
        let file=syn::parse_file("struct A { field: Option<Vec<Z>> } enum Z { Empty, Text(String), N { n: usize } } struct Broken(Arc<A>); struct Generic<T>(T);").unwrap();
        let mut out = String::new();
        let mut rejected = vec![];
        let mut ws = Workspace::default();
        ws.add("lib.rs", "demo", &file.items);
        assert_eq!(ws.emit(&mut out, &mut rejected), 2);
        assert!(out.contains("f_field: Option<Vec<demo.RustZ>>"));
        assert_eq!(rejected, ["demo.Broken", "demo.Generic"]);
    }

    #[test]
    fn resolve_grouped_aliases_and_reexports() {
        let mut ws = Workspace::default();
        for (path, ns, src) in [
            (
                "src/lib.rs",
                "p.root",
                "mod model; mod api; pub use model::Key;",
            ),
            ("src/model.rs", "p.model", "pub struct Key(pub u64);"),
            (
                "src/api/mod.rs",
                "p.api",
                "use super::{Key as Id}; struct Info<'a>{id:Id, labels: &'a [String], map:HashMap<String,usize>}",
            ),
        ] {
            ws.add(path, ns, &syn::parse_file(src).unwrap().items)
        }
        let mut out = String::new();
        let mut rejected = vec![];
        assert_eq!(ws.emit(&mut out, &mut rejected), 2);
        assert!(out.contains("f_id: p.model.RustKey"));
        assert!(out.contains("f_labels: Vec<str>"));
        assert!(out.contains("f_map: std.Map<str, u64>"));
    }
    #[test]
    fn conflicting_paths_are_unresolved() {
        let mut ws = Workspace::default();
        for (f, ns, src) in [
            (
                "src/lib.rs",
                "p.root",
                "mod api; use api::Id; struct Name(Id);",
            ),
            ("src/api.rs", "p.a", "pub struct Id(u64);"),
            ("src/api/mod.rs", "p.b", "pub struct Id(String);"),
        ] {
            ws.add(f, ns, &syn::parse_file(src).unwrap().items)
        }
        let mut rejected = vec![];
        assert_eq!(ws.emit(&mut String::new(), &mut rejected), 2);
        assert_eq!(rejected, ["p.root.Name"]);
    }
}
