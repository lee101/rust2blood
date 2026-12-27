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
