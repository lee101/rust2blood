//! Resolve a bounded same-file dependency closure. Keep declaration order and
//! reject ambiguous definitions instead of picking an arbitrary cfg branch.
use std::collections::{BTreeMap, BTreeSet};
use syn::{File, Item, visit::Visit};
struct References(BTreeSet<String>);
impl<'a> Visit<'a> for References {
    fn visit_path(&mut self, p: &'a syn::Path) {
        if p.leading_colon.is_none()
            && let Some(s) = p.segments.first()
        {
            self.0.insert(s.ident.to_string());
        }
        syn::visit::visit_path(self, p)
    }
    fn visit_expr_path(&mut self, p: &'a syn::ExprPath) {
        if p.qself.is_none()
            && let Some(id) = p.path.get_ident()
        {
            self.0.insert(id.to_string());
        }
        syn::visit::visit_expr_path(self, p)
    }
}

pub struct Index<'a> {
    file: &'a File,
    names: BTreeMap<String, Vec<usize>>,
}
impl<'a> Index<'a> {
    pub fn new(file: &'a File) -> Self {
        let mut names = BTreeMap::<String, Vec<usize>>::new();
        for (i, item) in file.items.iter().enumerate() {
            let ident = match item {
                Item::Fn(f) => &f.sig.ident,
                Item::Const(c) => &c.ident,
                Item::Enum(e) => &e.ident,
                Item::Struct(s) => &s.ident,
                _ => continue,
            };
            names.entry(ident.to_string()).or_default().push(i);
        }
        Self { file, names }
    }
    pub fn select(&self, roots: &[String]) -> Result<File, String> {
        let mut todo = roots.to_vec();
        let mut selected = BTreeSet::new();
        while let Some(name) = todo.pop() {
            let indices = self
                .names
                .get(&name)
                .ok_or_else(|| format!("unknown local item {name}"))?;
            let [i] = indices.as_slice() else {
                return Err(format!("ambiguous local item {name}"));
            };
            if !selected.insert(*i) {
                continue;
            }
            let mut visitor = References(BTreeSet::new());
            visitor.visit_item(&self.file.items[*i]);
            todo.extend(visitor.0.into_iter().filter(|n| self.names.contains_key(n)));
        }
        if selected.is_empty() {
            return Err("missing root function".into());
        }
        Ok(File {
            attrs: self.file.attrs.clone(),
            shebang: None,
            items: selected
                .into_iter()
                .map(|i| self.file.items[i].clone())
                .collect(),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transitive_and_deterministic() {
        let file=syn::parse_file("const C:usize=4; fn twice(a:usize)->usize{a*C} fn outer(x:usize)->usize{twice(x)} async fn other(){}").unwrap();
        let selected = Index::new(&file).select(&["outer".into()]).unwrap();
        assert_eq!(selected.items.len(), 3);
        let result = rust2blood::translate_module(&selected, "demo").unwrap();
        assert!(result.contains("v_a * 4"));
        assert!(!result.contains("other"));
    }
    #[test]
    fn duplicate_or_missing_is_an_error() {
        let file = syn::parse_file("fn a(){} #[cfg(unix)] fn a(){}").unwrap();
        for name in ["a", "b"] {
            assert!(Index::new(&file).select(&[name.into()]).is_err())
        }
    }
}

// Explicitly selected declarations share one namespace. Do not infer
// dependencies by matching unqualified names across unrelated Rust modules.
pub fn type_member(file: &File, selector: &str) -> Result<Item, String> {
    if file.attrs.iter().any(|a| !a.path().is_ident("doc")) {
        return Err("unsupported source file attribute".into());
    }
    let mut found = vec![];
    for item in &file.items {
        match item {
            Item::Fn(f) if f.sig.ident == selector => found.push(item.clone()),
            Item::Struct(s) if s.ident == selector => found.push(item.clone()),
            Item::Enum(e) if e.ident == selector => found.push(item.clone()),
            Item::Impl(block) if block.trait_.is_none() => {
                let Some((owner, method)) = selector.split_once("::") else {
                    continue;
                };
                let syn::Type::Path(path) = &*block.self_ty else {
                    continue;
                };
                if path.qself.is_some()
                    || path.path.leading_colon.is_some()
                    || path.path.segments.len() != 1
                    || path.path.segments[0].ident != owner
                {
                    continue;
                }
                for member in &block.items {
                    if matches!(member,syn::ImplItem::Fn(f) if f.sig.ident==method) {
                        let mut selected = block.clone();
                        selected.items = vec![member.clone()];
                        found.push(Item::Impl(selected));
                    }
                }
            }
            _ => {}
        }
    }
    if found.len() != 1 {
        return Err(format!("expected a unique declaration for {selector}"));
    }
    Ok(found.remove(0))
}

#[test]
fn joined_types() {
    let source=syn::parse_file("struct Chunk{parts:Vec<Part>} impl Chunk{fn is_empty(&self)->bool{self.parts.is_empty()} fn ignore(&self){panic!()}}").unwrap();
    let other = syn::parse_file("enum Part{Text(String)}").unwrap();
    let joined = File {
        shebang: None,
        attrs: vec![],
        items: vec![
            type_member(&source, "Chunk").unwrap(),
            type_member(&source, "Chunk::is_empty").unwrap(),
            type_member(&other, "Part").unwrap(),
        ],
    };
    let code = rust2blood::translate_types(&joined, "fixture").unwrap();
    assert!(
        code.contains("Vec<Part>") && code.contains("Chunk.is_empty") && !code.contains("ignore")
    );
    assert!(type_member(&source, "Other::is_empty").is_err());
    assert!(type_member(&syn::parse_file("enum A{} enum A{}").unwrap(), "A").is_err());
}
