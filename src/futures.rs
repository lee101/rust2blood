//! Resumable, side-effect-free Boolean control flow. A poll that yields
//! Pending preserves both the program counter and the child future's state.
use std::collections::{BTreeMap, BTreeSet};
use syn::{
    Expr, FnArg, GenericArgument, Item, ItemFn, Pat, PathArguments, ReturnType, Stmt, Type,
    TypeParamBound,
};

fn future(ty: &Type) -> bool {
    let Type::ImplTrait(t) = ty else { return false };
    let Some(TypeParamBound::Trait(b)) = t.bounds.first() else {
        return false;
    };
    if t.bounds.len() != 1
        || b.lifetimes.is_some()
        || !matches!(b.modifier, syn::TraitBoundModifier::None)
    {
        return false;
    }
    let path = b
        .path
        .segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect::<Vec<_>>()
        .join("::");
    if !matches!(
        path.as_str(),
        "Future" | "std::future::Future" | "core::future::Future"
    ) {
        return false;
    }
    let PathArguments::AngleBracketed(args) = &b.path.segments.last().unwrap().arguments else {
        return false;
    };
    matches!(args.args.first(),Some(GenericArgument::AssocType(a)) if args.args.len()==1&&a.ident=="Output"&&matches!(&a.ty,Type::Path(p) if p.path.is_ident("bool")))
}
#[derive(Default)]
struct Flow {
    fields: BTreeMap<String, bool>,
    polled: BTreeSet<String>,
    blocks: Vec<String>,
}
impl Flow {
    fn emit(&mut self, e: &Expr, yes: usize, no: usize) -> Result<usize, String> {
        let line = match e {
            Expr::Paren(p) if p.attrs.is_empty() => return self.emit(&p.expr, yes, no),
            Expr::Unary(u) if u.attrs.is_empty() && matches!(u.op, syn::UnOp::Not(_)) => {
                return self.emit(&u.expr, no, yes);
            }
            Expr::Binary(b)
                if b.attrs.is_empty() && matches!(b.op, syn::BinOp::And(_) | syn::BinOp::Or(_)) =>
            {
                let right = self.emit(&b.right, yes, no)?;
                return if matches!(b.op, syn::BinOp::And(_)) {
                    self.emit(&b.left, right, no)
                } else {
                    self.emit(&b.left, yes, right)
                };
            }
            Expr::If(i) if i.attrs.is_empty() => {
                let [Stmt::Expr(a, None)] = i.then_branch.stmts.as_slice() else {
                    return Err("expected Boolean arm".into());
                };
                let (_, b) = i.else_branch.as_ref().ok_or("expected else")?;
                let left = self.emit(a, yes, no)?;
                let right = self.emit(b, yes, no)?;
                return self.emit(&i.cond, left, right);
            }
            Expr::Block(b)
                if b.attrs.is_empty()
                    && b.label.is_none()
                    && let [Stmt::Expr(e, None)] = b.block.stmts.as_slice() =>
            {
                return self.emit(e, yes, no);
            }
            Expr::Lit(l)
                if l.attrs.is_empty()
                    && let syn::Lit::Bool(b) = &l.lit =>
            {
                return Ok(if b.value { yes } else { no });
            }
            Expr::Path(p)
                if p.attrs.is_empty()
                    && p.qself.is_none()
                    && let Some(n) = p.path.get_ident()
                    && self.fields.get(&n.to_string()) == Some(&false) =>
            {
                format!("s.pc = if s.arg_{n} {{ {yes} }} else {{ {no} }}")
            }
            Expr::Await(a)
                if a.attrs.is_empty()
                    && let Expr::Path(p) = &*a.base
                    && p.attrs.is_empty()
                    && p.qself.is_none()
                    && let Some(n) = p.path.get_ident()
                    && self.fields.get(&n.to_string()) == Some(&true) =>
            {
                if !self.polled.insert(n.to_string()) {
                    return Err("future consumed more than once".into());
                }
                format!(
                    "match s.arg_{n}.poll() {{\n                    .Pending => {{ return .Pending }},\n                    .Complete => {{ s.pc = 2; return .Complete }},\n                    .Ready(value) => {{ s.pc = if value {{ {yes} }} else {{ {no} }} }},\n                }}"
                )
            }
            _ => return Err("unsupported async expression".into()),
        };
        let id = self.blocks.len() + 3;
        self.blocks
            .push(format!("            {id} => {{ {line} }},"));
        Ok(id)
    }
}
fn lower(f: &ItemFn) -> Result<String, String> {
    let sig = &f.sig;
    if !f
        .attrs
        .iter()
        .all(|a| a.path().is_ident("doc") || a.path().is_ident("allow"))
        || sig.asyncness.is_none()
        || sig.unsafety.is_some()
        || sig.abi.is_some()
        || sig.variadic.is_some()
        || !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
        || !matches!(&sig.output,ReturnType::Type(_,t) if matches!(&**t,Type::Path(p) if p.path.is_ident("bool")))
    {
        return Err("expected async fn returning bool".into());
    }
    let [Stmt::Expr(e, None)] = f.block.stmts.as_slice() else {
        return Err("expected single async expression".into());
    };
    let mut flow = Flow::default();
    let (mut params, mut bounds, mut args, mut fields, mut init) =
        (vec![], vec![], vec![], vec![], vec![]);
    for arg in &sig.inputs {
        let FnArg::Typed(a) = arg else {
            return Err("receiver".into());
        };
        let Pat::Ident(id) = &*a.pat else {
            return Err("argument pattern".into());
        };
        let n = &id.ident;
        if !a.attrs.is_empty()
            || !id.attrs.is_empty()
            || flow.fields.contains_key(&n.to_string())
            || id.subpat.is_some()
            || id.by_ref.is_some()
            || !super::ident(&n.to_string())
        {
            return Err("invalid argument".into());
        }
        let task = future(&a.ty);
        let ty = if task {
            let t = format!("F{}", params.len());
            bounds.push(format!("{t}: Future<bool>"));
            params.push(t.clone());
            t
        } else if matches!(&*a.ty,Type::Path(p) if p.path.is_ident("bool")) {
            "bool".into()
        } else {
            return Err("expected bool or Future<Output=bool>".into());
        };
        let mode = if task { "move " } else { "" };
        flow.fields.insert(n.to_string(), task);
        fields.push(format!("arg_{n}: {ty}"));
        args.push(format!("{mode}a_{n}: {ty}"));
        init.push(format!("arg_{n}: {mode}a_{n}"));
    }
    let entry = flow.emit(e, 1, 0)?;
    let name = &sig.ident;
    let generic = |names: Vec<String>| {
        if names.is_empty() {
            String::new()
        } else {
            format!("<{}>", names.join(", "))
        }
    };
    let params = generic(params);
    let bounds = generic(bounds);
    let args = args.join(", ");
    let fields = fields.join(", ");
    let init = init.join(", ");
    let blocks = flow.blocks.join("\n");
    Ok(format!(
        r#"
pub struct Task_{name}{params} {{ pc: u64, {fields} }}
pub fn {name}{bounds}({args}) -> Task_{name}{params} {{
    Task_{name} {{ pc: {entry}, {init} }}
}}
impl{bounds} Future<bool> for Task_{name}{params} {{
    fn poll(mut s: Self) -> Poll<bool> {{
        loop {{
            match s.pc {{
            0 => {{ s.pc = 2; return .Ready(false) }},
            1 => {{ s.pc = 2; return .Ready(true) }},
{blocks}
            _ => {{ return .Complete }},
            }}
        }}
    }}
}}
"#
    ))
}
pub fn generate(file: &syn::File, ns: &str, names: &[String]) -> Result<String, String> {
    if names.is_empty() || file.attrs.iter().any(|a| !a.path().is_ident("doc")) {
        return Err("expected unconditional source and selected async functions".into());
    }
    let mut out = format!(
        "namespace {ns}\n\npub enum Poll<T> {{ Pending, Ready(T), Complete }}\npub trait Future<T> {{ fn poll(mut s: Self) -> Poll<T> from {{}} }}\n"
    );
    let mut seen = BTreeSet::new();
    for name in names {
        if !seen.insert(name) || !super::ident(name) {
            return Err("invalid async selection".into());
        }
        let mut funcs = file.items.iter().filter_map(|i| match i {
            Item::Fn(f) if f.sig.ident == name => Some(f),
            _ => None,
        });
        let f = funcs.next().ok_or("no matching async function")?;
        if funcs.next().is_some() {
            return Err("ambiguous async selection".into());
        }
        out += &lower(f)?;
    }
    Ok(out)
}
#[test]
fn safe_subset() {
    let translate = |s: &str| generate(&syn::parse_file(s).unwrap(), "demo", &["query".into()]);
    let out=translate("async fn query(a:impl Future<Output=bool>, b:impl Future<Output=bool>)->bool{a.await || !b.await}").unwrap();
    assert!(out.contains("return .Pending"));
    assert_eq!(out.matches(".poll()").count(), 2);
    for bad in [
        "async fn query(a:impl Future<Output=bool>)->bool{a.await && a.await}",
        "async fn query()->bool{external().await}",
        "#[cfg(windows)] async fn query()->bool{true}",
        "async fn query(s:&str)->bool{true}",
        "async fn query(x:bool,x:bool)->bool{x}",
    ] {
        assert!(translate(bad).is_err());
    }
}
