//! Validate immutable snapshots and inline pure calls before control-flow lowering.
use super::*;
use syn::{
    Token,
    fold::Fold,
    parse::{Parse, ParseStream},
};

pub struct Pattern {
    pub field: syn::ExprField,
    pub cases: Vec<syn::PatPath>,
}
impl Parse for Pattern {
    fn parse(s: ParseStream) -> syn::Result<Self> {
        let field = s.parse()?;
        s.parse::<Token![,]>()?;
        let pat = Pat::parse_single(s)?;
        if s.peek(Token![,]) {
            s.parse::<Token![,]>()?;
        }
        let fail = || s.error("expected Some(Enum::Case | ...)");
        let Pat::TupleStruct(t) = pat else {
            return Err(fail());
        };
        if !t.path.is_ident("Some")
            || t.elems.len() != 1
            || t.qself.is_some()
            || !t.attrs.is_empty()
        {
            return Err(fail());
        }
        let cases = match t.elems.into_iter().next().unwrap() {
            Pat::Or(o) if o.attrs.is_empty() => o.cases.into_iter().collect(),
            p => vec![p],
        };
        let cases = cases
            .into_iter()
            .map(|p| match p {
                Pat::Path(p)
                    if p.path.segments.len() == 2
                        && p.qself.is_none()
                        && p.attrs.is_empty()
                        && p.path.leading_colon.is_none()
                        && p.path.segments.iter().all(|x| x.arguments.is_empty()) =>
                {
                    Ok(p)
                }
                _ => Err(fail()),
            })
            .collect::<syn::Result<_>>()?;
        Ok(Self { field, cases })
    }
}
pub fn plain(e: &Expr) -> Option<String> {
    if let Expr::Path(p) = e
        && p.qself.is_none()
        && p.attrs.is_empty()
    {
        Some(p.path.get_ident()?.to_string())
    } else {
        None
    }
}
fn name(ty: &Type) -> Option<String> {
    if let Type::Path(p) = ty
        && p.qself.is_none()
    {
        Some(p.path.get_ident()?.to_string())
    } else {
        None
    }
}
fn field_type(t: &Type) -> Option<String> {
    match name(t).as_deref() {
        Some("String") => return Some("str".into()),
        Some("bool") => return Some("bool".into()),
        _ => {}
    }
    if let Type::Path(p) = t
        && p.qself.is_none()
        && p.path.segments.len() == 1
        && p.path.segments[0].ident == "Option"
        && let PathArguments::AngleBracketed(args) = &p.path.segments[0].arguments
        && args.args.len() == 1
        && let GenericArgument::Type(inner) = args.args.first()?
    {
        let n = name(inner)?;
        if !super::super::ident(&n) {
            return None;
        }
        return Some(format!(
            "Option<{}>",
            if n == "String" { "str" } else { &n }
        ));
    }
    None
}
fn check(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().all(|a| {
        ["derive", "doc", "serde", "ts", "allow"]
            .iter()
            .any(|n| a.path().is_ident(n))
    })
}
#[derive(Default)]
pub struct Schema {
    pub records: BTreeMap<String, BTreeMap<String, String>>,
    pub enums: BTreeMap<String, BTreeSet<String>>,
}
impl Schema {
    pub fn record(&mut self, file: &syn::File, n: &str) -> Result<(), String> {
        if self.records.contains_key(n) {
            return Ok(());
        }
        let mut records = file.items.iter().filter_map(|i| match i {
            Item::Struct(s) if s.ident == n => Some(s),
            _ => None,
        });
        let s = records.next().ok_or("missing record definition")?;
        if records.next().is_some()
            || !check(&s.attrs)
            || !s.generics.params.is_empty()
            || s.generics.where_clause.is_some()
            || !super::super::ident(n)
        {
            return Err("unsupported record".into());
        }
        let mut fields = BTreeMap::new();
        for f in &s.fields {
            let key = f.ident.as_ref().ok_or("expected named fields")?.to_string();
            let ty = field_type(&f.ty).ok_or("unsupported snapshot field")?;
            if !check(&f.attrs)
                || !super::super::ident(&key)
                || fields.insert(key, ty.clone()).is_some()
            {
                return Err("invalid snapshot field".into());
            }
            if let Some(tag) = ty.strip_prefix("Option<").and_then(|t| t.strip_suffix('>'))
                && tag != "str"
            {
                let mut enums = file.items.iter().filter_map(|i| match i {
                    Item::Enum(e) if e.ident == tag => Some(e),
                    _ => None,
                });
                let e = enums.next().ok_or("expected optional enum")?;
                if enums.next().is_some()
                    || !check(&e.attrs)
                    || !e.generics.params.is_empty()
                    || e.generics.where_clause.is_some()
                {
                    return Err("unsupported enum".into());
                }
                let mut cases = BTreeSet::new();
                for v in &e.variants {
                    if !matches!(v.fields, syn::Fields::Unit)
                        || v.discriminant.is_some()
                        || !check(&v.attrs)
                        || !super::super::ident(&v.ident.to_string())
                        || !cases.insert(v.ident.to_string())
                    {
                        return Err("expected unit enum".into());
                    }
                }
                self.enums.insert(tag.to_owned(), cases);
            }
        }
        self.records.insert(n.to_owned(), fields);
        Ok(())
    }
    pub fn emit(&self) -> String {
        let mut result = String::new();
        for (name, cases) in &self.enums {
            let variants = cases
                .iter()
                .map(|c| format!("V{c}"))
                .collect::<Vec<_>>()
                .join(", ");
            result += &format!("@derive(std.Eq)\npub enum {name} {{ {variants} }}\n");
        }
        for (name, fields) in &self.records {
            let props = fields
                .iter()
                .map(|(n, t)| format!("pub f_{n}: {t}"))
                .collect::<Vec<_>>()
                .join(", ");
            result += &format!("pub struct {name} {{ {props} }}\n");
        }
        result
    }
}
pub fn reference(t: &Type) -> Option<String> {
    if let Type::Reference(r) = t
        && r.mutability.is_none()
    {
        name(&r.elem)
    } else {
        None
    }
}
pub struct Substitute(pub BTreeMap<String, Expr>, pub bool);
impl Fold for Substitute {
    fn fold_expr(&mut self, e: Expr) -> Expr {
        if let Some(n) = plain(&e) {
            if let Some(arg) = self.0.get(&n) {
                return arg.clone();
            }
            self.1 = true;
        }
        if matches!(e, Expr::Macro(_) | Expr::Call(_)) {
            self.1 = true
        }
        syn::fold::fold_expr(self, e)
    }
}
