//! Resumable, side-effect-free Boolean control flow. A poll that yields
//! Pending preserves both the program counter and the child future's state.
mod inputs;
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
struct Flow<'a> {
    snapshots: BTreeMap<String, BTreeMap<String, String>>,
    enums: BTreeMap<String, BTreeSet<String>>,
    helpers: BTreeMap<String, &'a ItemFn>,
    fields: BTreeMap<String, bool>,
    polled: BTreeSet<String>,
    blocks: Vec<String>,
}
impl Flow<'_> {
    fn field(&self, f: &syn::ExprField) -> Result<(String, String), String> {
        let key = inputs::plain(&f.base).ok_or("expected snapshot argument")?;
        let syn::Member::Named(member) = &f.member else {
            return Err("named field required".into());
        };
        if !f.attrs.is_empty() {
            return Err("field attributes".into());
        }
        let t = self
            .snapshots
            .get(&key)
            .and_then(|s| s.get(&member.to_string()))
            .ok_or("unknown snapshot field")?;
        Ok((format!("s.arg_{key}.f_{member}"), t.clone()))
    }
    fn inline(&self, c: &syn::ExprCall) -> Result<Expr, String> {
        use syn::fold::Fold;
        let n = inputs::plain(&c.func).ok_or("expected helper")?;
        let f = self
            .helpers
            .get(&n)
            .ok_or("select the awaited helper too")?;
        if !c.attrs.is_empty() || f.sig.inputs.len() != c.args.len() {
            return Err("invalid call".into());
        }
        let mut sub = inputs::Substitute(BTreeMap::new(), false);
        for (param, arg) in f.sig.inputs.iter().zip(&c.args) {
            let FnArg::Typed(a) = param else {
                return Err("unexpected receiver".into());
            };
            let Pat::Ident(id) = &*a.pat else {
                return Err("expected named argument".into());
            };
            let task = future(&a.ty);
            if inputs::reference(&a.ty).is_some()
                || !match arg {
                    Expr::Field(field) => !task && self.field(field)?.1 == "bool",
                    Expr::Lit(l) => {
                        !task && l.attrs.is_empty() && matches!(l.lit, syn::Lit::Bool(_))
                    }
                    _ => inputs::plain(arg).is_some_and(|n| {
                        self.fields.get(&n) == Some(&task) && !self.snapshots.contains_key(&n)
                    }),
                }
            {
                return Err("expected pure argument with matching type".into());
            }
            sub.0.insert(id.ident.to_string(), arg.clone());
        }
        let [Stmt::Expr(e, None)] = f.block.stmts.as_slice() else {
            return Err("expected single expression".into());
        };
        let body = sub.fold_expr(e.clone());
        if sub.1 {
            return Err("unsupported nested helper".into());
        }
        Ok(body)
    }

    fn emit(&mut self, e: &Expr, yes: usize, no: usize) -> Result<usize, String> {
        let line = match e {
            Expr::Field(f) => {
                let (field, ty) = self.field(f)?;
                if ty != "bool" {
                    return Err("expected boolean field".into());
                }
                format!("s.pc = if {field} {{ {yes} }} else {{ {no} }}")
            }
            Expr::Macro(m) if m.attrs.is_empty() && m.mac.path.is_ident("matches") => {
                let pat = m
                    .mac
                    .parse_body::<inputs::Pattern>()
                    .map_err(|e| e.to_string())?;
                let (field, ty) = self.field(&pat.field)?;
                let mut tests = vec![];
                for case in pat.cases {
                    let tag = case.path.segments[0].ident.to_string();
                    let variant = case.path.segments[1].ident.to_string();
                    if ty != format!("Option<{tag}>")
                        || !self.enums.get(&tag).is_some_and(|v| v.contains(&variant))
                    {
                        return Err("invalid enum pattern".into());
                    }
                    tests.push(format!("{field} == .Some({tag}.V{variant})"));
                }
                let test = tests.join(" || ");
                format!("s.pc = if {test} {{ {yes} }} else {{ {no} }}")
            }
            Expr::Await(a)
                if a.attrs.is_empty()
                    && let Expr::Call(c) = &*a.base =>
            {
                let expr = self.inline(c)?;
                return self.emit(&expr, yes, no);
            }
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
                    && !self.snapshots.contains_key(&n.to_string())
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
        Ok(self.block(&line))
    }

    fn block(&mut self, line: &str) -> usize {
        let id = self.blocks.len() + 3;
        self.blocks
            .push(format!("            {id} => {{ {line} }},"));
        id
    }

    // Build continuations backwards. Pop each local before translating its
    // initializer so that forward references and self references fail.
    fn body(
        &mut self,
        stmts: &[Stmt],
        fields: &mut Vec<String>,
        init: &mut Vec<String>,
    ) -> Result<usize, String> {
        enum Step<'a> {
            Bind(String, &'a Expr),
            Guard(&'a Expr, &'a Expr),
        }
        let Some((last, prefix)) = stmts.split_last() else {
            return Err("empty async body".into());
        };
        let mut steps = vec![];
        for stmt in prefix {
            match stmt {
                Stmt::Local(l)
                    if l.attrs.is_empty()
                        && let Some(value) = &l.init
                        && value.diverge.is_none() =>
                {
                    let pat = match &l.pat {
                        Pat::Type(t)
                            if t.attrs.is_empty()
                                && matches!(&*t.ty,Type::Path(p) if p.path.is_ident("bool")) =>
                        {
                            &*t.pat
                        }
                        p => p,
                    };
                    let Pat::Ident(p) = pat else {
                        return Err("expected local Boolean".into());
                    };
                    let name = p.ident.to_string();
                    if p.mutability.is_some()
                        || p.by_ref.is_some()
                        || p.subpat.is_some()
                        || !p.attrs.is_empty()
                        || !crate::ident(&name)
                        || self.fields.insert(name.clone(), false).is_some()
                        || self.helpers.contains_key(&name)
                    {
                        return Err("invalid or shadowed binding".into());
                    }
                    fields.push(format!("arg_{name}: bool"));
                    init.push(format!("arg_{name}: false"));
                    steps.push(Step::Bind(name, &value.expr));
                }
                Stmt::Expr(Expr::If(i), _)
                    if i.attrs.is_empty()
                        && i.else_branch.is_none()
                        && let [Stmt::Expr(Expr::Return(r), _)] =
                            i.then_branch.stmts.as_slice()
                        && r.attrs.is_empty()
                        && let Some(e) = &r.expr =>
                {
                    steps.push(Step::Guard(&i.cond, e));
                }
                _ => return Err("expected a Boolean binding or early return".into()),
            }
        }
        let tail = match last {
            Stmt::Expr(Expr::Return(r), _) if r.attrs.is_empty() => {
                r.expr.as_deref().ok_or("empty return")?
            }
            Stmt::Expr(e, None) => e,
            _ => return Err("expected Boolean result".into()),
        };
        let mut next = self.emit(tail, 1, 0)?;
        for step in steps.into_iter().rev() {
            next = match step {
                Step::Bind(name, expr) => {
                    self.fields.remove(&name);
                    let yes = self.block(&format!("s.arg_{name} = true; s.pc = {next}"));
                    let no = self.block(&format!("s.arg_{name} = false; s.pc = {next}"));
                    self.emit(expr, yes, no)?
                }
                Step::Guard(cond, result) => {
                    let early = self.emit(result, 1, 0)?;
                    self.emit(cond, early, next)?
                }
            }
        }
        Ok(next)
    }
}
fn lower(
    f: &ItemFn,
    file: &syn::File,
    schema: &mut inputs::Schema,
    helpers: &BTreeMap<String, &ItemFn>,
) -> Result<String, String> {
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
    let mut flow = Flow {
        helpers: helpers.clone(),
        ..Flow::default()
    };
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
        let ty = if let Some(record) = inputs::reference(&a.ty) {
            schema.record(file, &record)?;
            flow.snapshots
                .insert(n.to_string(), schema.records[&record].clone());
            flow.enums.clone_from(&schema.enums);
            record
        } else if task {
            let t = format!("F{}", params.len());
            bounds.push(format!("{t}: Future<bool>"));
            params.push(t.clone());
            t
        } else if matches!(&*a.ty,Type::Path(p) if p.path.is_ident("bool")) {
            "bool".into()
        } else {
            return Err("expected bool or Future<Output=bool>".into());
        };
        let mode = if task || flow.snapshots.contains_key(&n.to_string()) {
            "move "
        } else {
            ""
        };
        flow.fields.insert(n.to_string(), task);
        fields.push(format!("arg_{n}: {ty}"));
        args.push(format!("{mode}a_{n}: {ty}"));
        init.push(format!("arg_{n}: {mode}a_{n}"));
    }
    let entry = flow.body(&f.block.stmts, &mut fields, &mut init)?;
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
    let mut helpers = BTreeMap::new();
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
        helpers.insert(name.clone(), f);
    }
    let mut schema = inputs::Schema::default();
    let mut body = String::new();
    for name in names {
        body += &lower(helpers[name], file, &mut schema, &helpers)?;
    }
    out += &schema.emit();
    out += &body;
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
        "async fn query()->bool{let x=x; x}",
        "async fn query(a:bool)->bool{let a=true; a}",
        "async fn query()->bool{let x=y;let y=false;x}",
        "async fn query()->bool{let mut x=true;x}",
        "async fn query(a:impl Future<Output=bool>)->bool{let x=a.await; a.await || x}",
        "async fn query(x:bool,x:bool)->bool{x}",
    ] {
        assert!(translate(bad).is_err());
    }
}

#[test]
fn typed_call() {
    let src = "enum Status{Idle,Busy} struct State{status:Option<Status>,active:bool}
    async fn inner(flag:bool,p:impl Future<Output=bool>)->bool{flag && p.await}
    async fn outer(s:&State,q:impl Future<Output=bool>)->bool{
        matches!(s.status,Some(Status::Idle)) && inner(s.active,q).await
    }";
    let run = |s: &str| {
        generate(
            &syn::parse_file(s).unwrap(),
            "test",
            &["outer".into(), "inner".into()],
        )
    };
    let out = run(src).unwrap();
    assert!(out.contains("s.arg_q.poll()"));
    for (from, to) in [
        ("Status::Idle", "Status::Missing"),
        ("s.active", "s.status"),
        ("s.active", "s.missing"),
        ("s.active,q", "q,s.active"),
        ("inner(s.active,q)", "outer(s,q)"),
        ("flag && p.await", "inner(flag,p).await"),
        ("s.active", "side_effect()"),
        ("active:bool", "#[cfg(test)]active:bool"),
    ] {
        assert!(run(&src.replace(from, to)).is_err(), "{to}")
    }
}
