//! Small, strict source-to-source frontend for 64-bit Blood targets.
mod effects;
pub use effects::{Effects, translate_effects, translate_provider_calls};
mod generic;
pub use generic::translate as translate_types;
pub use generic::{translate_with_defaults, translate_with_methods};
mod iterators;
pub use iterators::translate_unicode17;
mod maps;
mod options;
mod reductions;
mod utf8;
pub use maps::specialize as specialize_pairs;
mod module;
mod variants;
pub use module::{
    translate_linked, translate_module, translate_program, translate_with_char_binding,
};
use std::collections::{BTreeMap, BTreeSet};
use syn::{BinOp, Block, Expr, FnArg, Item, ItemFn, Lit, Pat, ReturnType, Stmt, Type};

type Result<T> = std::result::Result<T, String>;
fn ty(t: &Type) -> Result<String> {
    match t {
        Type::Path(p) if p.path.is_ident("usize") || p.path.is_ident("u64") => Ok("u64".into()),
        Type::Path(p) if p.path.is_ident("bool") => Ok("bool".into()),
        Type::Reference(r)
            if r.mutability.is_none()
                && matches!(&*r.elem,Type::Path(p) if p.path.is_ident("str")) =>
        {
            Ok("str".into())
        }
        Type::Tuple(t) if t.elems.len() >= 2 => Ok(format!(
            "({})",
            t.elems
                .iter()
                .map(ty)
                .collect::<Result<Vec<_>>>()?
                .join(", ")
        )),
        _ => Err("unsupported type".into()),
    }
}
fn name(p: &Pat) -> Result<String> {
    match p {
        Pat::Ident(i) if i.by_ref.is_none() && i.mutability.is_none() && i.subpat.is_none() => {
            Ok(i.ident.to_string())
        }
        _ => Err("expected immutable name".into()),
    }
}
#[derive(Clone)]
struct AssociatedFunction {
    arity: usize,
    returns_self: bool,
    owned_vectors: BTreeSet<usize>,
    mutable: BTreeSet<usize>,
}

#[derive(Clone, Default)]
struct Scope {
    full: bool,
    entry: bool,
    result_return: bool,
    functions: BTreeSet<String>,
    imports: BTreeMap<String, (String, usize)>,
    effects: Effects,
    ok_types: BTreeMap<String, String>,
    methods: BTreeSet<String>,
    associated: BTreeMap<(String, String), AssociatedFunction>,
    in_loop: bool,
    taken_records: BTreeSet<String>,
    indexed_records: BTreeSet<String>,
    returned_local: Option<(String, String)>,
    consumed_items: BTreeSet<String>,
    associated_output: Option<String>,
    consumes_self: bool,
    mutable_inputs: BTreeSet<String>,
    moved_params: BTreeSet<String>,
    trait_methods: BTreeSet<(String, String)>,
    unsigned: BTreeSet<String>,
    types: BTreeSet<String>,
    defaults: BTreeSet<String>,
    generic_records: BTreeMap<String, usize>,
    native_methods: BTreeSet<(String, String)>,
    native_receivers: BTreeSet<String>,
    enum_params: BTreeMap<String, Vec<String>>,
    payloads: BTreeMap<(String, String), Vec<(String, String)>>,
    variants: BTreeMap<String, BTreeSet<String>>,
    owner: Option<String>,
    arrays: BTreeMap<String, Vec<String>>,
    constants: BTreeMap<String, String>,
    renamed: BTreeMap<String, String>,
    char_binding: Option<String>,
    unicode17: bool,
    field_types: BTreeMap<(String, String), String>,
    local_types: BTreeMap<String, String>,
    locals: BTreeSet<String>,
    borrowed_strings: BTreeSet<String>,
    into_strings: BTreeSet<String>,
    read_params: BTreeSet<String>,
}
impl Scope {
    fn expr(&self, e: &Expr) -> Result<String> {
        let rec = |e: &Expr| self.expr(e);
        if self.full
            && let Expr::If(i) = e
            && let Some(code) = self.conditional_binding(i)?
        {
            return Ok(code);
        }
        match e {
            Expr::Lit(s) if self.full && matches!(s.lit, Lit::Str(_)) => self.extended(e),
            Expr::Path(p) if self.full && p.path.is_ident("None") => self.extended(e),
            Expr::If(i) if self.full && i.else_branch.is_none() => self.extended(e),
            Expr::Lit(l)
                if self.full
                    && let Lit::Char(c) = &l.lit =>
            {
                Ok((c.value() as u32).to_string())
            }
            Expr::Tuple(t) if self.full && t.elems.is_empty() => Ok("()".into()),
            Expr::Lit(l) => match &l.lit {
                Lit::Int(n) if matches!(n.suffix(), "" | "usize" | "u64") => Ok(n
                    .base10_parse::<u64>()
                    .map_err(|e| e.to_string())?
                    .to_string()),
                Lit::Float(f) if self.full && matches!(f.suffix(), "" | "f64") => {
                    Ok(f.base10_digits().to_owned())
                }
                Lit::Byte(b) if self.full => Ok(b.value().to_string()),
                Lit::Bool(b) => Ok(b.value.to_string()),
                _ => Err("unsupported literal".into()),
            },
            Expr::Path(p) if p.path.get_ident().is_some() => {
                let k = p.path.get_ident().unwrap().to_string();
                if let Some(v) = self.renamed.get(&k) {
                    return Ok(v.clone());
                }
                if self.borrowed_strings.contains(&k) {
                    Ok(format!("v_{k}.clone()"))
                } else if self.locals.contains(&k) {
                    Ok(format!("v_{k}"))
                } else {
                    self.constants
                        .get(&k)
                        .cloned()
                        .ok_or(format!("unresolved identifier {k}"))
                }
            }
            Expr::Paren(p) => rec(&p.expr),
            Expr::Unary(u)
                if !self.full
                    && matches!(u.op, syn::UnOp::Not(_))
                    && self.infer(&u.expr) == Some("bool") =>
            {
                Ok(format!("!{}", rec(&u.expr)?))
            }
            Expr::Cast(c)
                if self.full && matches!(&*c.ty, Type::Path(t) if t.path.is_ident("f64")) =>
            {
                Ok(format!("({}).to_f64()", rec(&c.expr)?))
            }
            Expr::Cast(c)
                if self.full
                    && matches!(&*c.ty, Type::Path(t) if t.path.is_ident("i64"))
                    && matches!(&*c.expr,Expr::MethodCall(m) if m.method=="as_millis") =>
            {
                rec(&c.expr)
            }
            Expr::Cast(c)
                if self.full && matches!(&*c.ty,Type::Path(t) if t.path.is_ident("i32")) =>
            {
                Ok(format!("({}).to_i32()", self.expr(&c.expr)?))
            }
            Expr::Cast(c) if ty(&c.ty)? == "u64" => {
                let value = rec(&c.expr)?;
                if self.infer(&c.expr) == Some("bool") {
                    Ok(format!("(if {value} {{ 1u64 }} else {{ 0u64 }})"))
                } else if self.full && matches!(self.infer(&c.expr), Some("u8" | "u16" | "u32")) {
                    Ok(format!("({value}).to_u64()"))
                } else {
                    Ok(value)
                }
            }
            Expr::Binary(b)
                if self.full
                    && matches!(b.op, BinOp::Eq(_))
                    && matches!(&*b.left, Expr::Index(_))
                    && matches!(&*b.right, Expr::Unary(_)) =>
            {
                self.extended(e)
            }
            Expr::Binary(b) => {
                let op = match b.op {
                    BinOp::AddAssign(_) | BinOp::SubAssign(_)
                        if self.full && matches!(&*b.left, Expr::Path(_)) =>
                    {
                        return Ok(format!(
                            "{} {}= {}",
                            rec(&b.left)?,
                            if matches!(b.op, BinOp::AddAssign(_)) {
                                "+"
                            } else {
                                "-"
                            },
                            rec(&b.right)?
                        ));
                    }
                    BinOp::Add(_) => "+",
                    BinOp::Sub(_) => "-",
                    BinOp::Mul(_) => "*",
                    BinOp::Div(_) => "/",
                    BinOp::Rem(_) => "%",
                    BinOp::BitAnd(_) if self.full => "&",
                    BinOp::BitOr(_) if self.full => "|",
                    BinOp::BitXor(_) if self.full => "^",
                    BinOp::Shl(_) if self.full => "<<",
                    BinOp::Shr(_) if self.full => ">>",
                    BinOp::Eq(_) => "==",
                    BinOp::Ne(_) => "!=",
                    BinOp::Lt(_) => "<",
                    BinOp::Le(_) => "<=",
                    BinOp::Gt(_) => ">",
                    BinOp::Ge(_) => ">=",
                    BinOp::And(_) => "&&",
                    BinOp::Or(_) => "||",
                    _ => return Err("unsupported binary operator".into()),
                };
                Ok(format!("({} {op} {})", rec(&b.left)?, rec(&b.right)?))
            }
            Expr::Tuple(t) if t.elems.len() >= 2 => Ok(format!(
                "({})",
                t.elems
                    .iter()
                    .map(rec)
                    .collect::<Result<Vec<_>>>()?
                    .join(", ")
            )),
            Expr::MethodCall(m)
                if self.full
                    && matches!(
                        m.method.to_string().as_str(),
                        "next" | "unwrap_or" | "contains" | "any" | "all" | "is_some_and" | "count"
                    ) =>
            {
                self.extended(e)
            }
            Expr::MethodCall(m) if self.full && m.method == "collect" => self.extended(e),
            Expr::MethodCall(m)
                if self.full
                    && m.turbofish.is_none()
                    && m.method == "is_some"
                    && m.args.is_empty()
                    && matches!(&*m.receiver,Expr::MethodCall(c) if c.method=="insert") =>
            {
                self.replace_test(m)
            }
            Expr::MethodCall(m)
                if self.full
                    && m.method == "map"
                    && let Expr::MethodCall(it) = &*m.receiver
                    && self.infer(&it.receiver) == Some("Map<str, bool>")
                    && it.method == "iter"
                    && it.args.is_empty()
                    && m.args.len() == 1
                    && matches!(&m.args[0],Expr::Path(p) if p.path.segments.len()==2&&p.path.segments[0].ident=="String"&&p.path.segments[1].ident=="as_str") =>
            {
                Ok(format!(
                    "rust_sorted_keys({}.keys())",
                    self.arg(&it.receiver)?
                ))
            }
            Expr::MethodCall(m) if self.full && m.method == "map" => self.extended(e),
            Expr::MethodCall(m) if m.turbofish.is_none() => {
                let a = rec(&m.receiver)?;
                let method = m.method.to_string();
                match (method.as_str(), m.args.len()) {
                    ("saturating_mul" | "saturating_add" | "saturating_sub", 1) => {
                        let kind = self.infer(&m.receiver).unwrap_or("u64");
                        let b = rec(&m.args[0])?;
                        if kind == "u16" && method == "saturating_sub" {
                            return Ok(format!("rust_sat_sub16({a}, {b})"));
                        }
                        Ok(format!("std.{kind}.{method}({a}, {b})"))
                    }
                    ("len", 0) => Ok(format!(
                        "{}.len()",
                        a.strip_suffix(".clone()").unwrap_or(&a)
                    )),
                    ("div_ceil", 1) => {
                        let b = rec(&m.args[0])?;
                        Ok(format!(
                            "(({a} / {b}) + (if {a} % {b} == 0 {{ 0 }} else {{ 1 }}))"
                        ))
                    }
                    _ if self.full => self.extended(e),
                    _ => Err(format!("unsupported method {method}")),
                }
            }
            Expr::If(i) if self.full && matches!(&*i.cond, Expr::Let(_)) => {
                self.last_mut_variant(i)
            }
            Expr::If(i) => {
                let (_, other) = i.else_branch.as_ref().ok_or("expected else")?;
                Ok(format!(
                    "if {} {} else {}",
                    rec(&i.cond)?,
                    self.clone().block(&i.then_branch)?,
                    rec(other)?
                ))
            }
            Expr::Block(b) if b.label.is_none() => self.clone().block(&b.block),
            _ if self.full => self.extended(e),
            _ => Err("unsupported expression".into()),
        }
    }
    fn block(&mut self, b: &Block) -> Result<String> {
        if self.full {
            return self.statements(b);
        }
        let mut lines = vec![];
        for (index, s) in b.stmts.iter().enumerate() {
            match s {
                Stmt::Local(l) if l.attrs.is_empty() => {
                    let k = name(&l.pat)?;
                    let init = l.init.as_ref().ok_or("missing initializer")?;
                    if init.diverge.is_some() || self.locals.contains(&k) {
                        return Err("let-else or shadowing".into());
                    }
                    lines.push(format!("let v_{k} = {}", self.expr(&init.expr)?));
                    if self.infer(&init.expr) == Some("bool") {
                        self.local_types.insert(k.clone(), "bool".into());
                    }
                    self.locals.insert(k);
                }
                Stmt::Expr(e, None) if index + 1 == b.stmts.len() => lines.push(self.expr(e)?),
                _ => return Err("unsupported statement".into()),
            }
        }
        if !matches!(b.stmts.last(), Some(Stmt::Expr(_, None))) {
            return Err("expected tail expression".into());
        }
        Ok(format!(
            "{{\n    {}\n}}",
            lines.join("\n    ").replace("\n}", "\n    }")
        ))
    }
    fn function(mut self, f: &ItemFn) -> Result<String> {
        let s = &f.sig;
        if s.asyncness.is_some()
            || s.unsafety.is_some()
            || s.abi.is_some()
            || s.variadic.is_some()
            || !s.generics.params.is_empty()
            || s.generics.where_clause.is_some()
            || f.attrs.iter().any(|a| !a.path().is_ident("doc"))
        {
            return Err("unsupported signature or attributes".into());
        }
        let ReturnType::Type(_, t) = &s.output else {
            return Err("missing return type".into());
        };
        let mut args = vec![];
        for a in &s.inputs {
            let FnArg::Typed(a) = a else {
                return Err("receiver".into());
            };
            if !a.attrs.is_empty() {
                return Err("parameter attributes".into());
            }
            let k = name(&a.pat)?;
            let arg_ty = ty(&a.ty)?;
            if arg_ty == "str" {
                self.borrowed_strings.insert(k.clone());
            }
            args.push(format!("v_{k}: {arg_ty}"));
            self.local_types.insert(k.clone(), arg_ty);
            self.locals.insert(k);
        }
        Ok(format!(
            "pub fn {}({}) -> {} {}",
            s.ident,
            args.join(", "),
            ty(t)?,
            self.block(&f.block)?
        ))
    }
}
fn scope(file: &syn::File) -> Scope {
    let mut sc = Scope::default();
    for item in &file.items {
        if let Item::Struct(record) = item {
            for field in &record.fields {
                if let Some(key) = &field.ident
                    && let Ok(ty) = module::module_type(&field.ty, &BTreeSet::new(), None)
                {
                    sc.field_types
                        .insert((record.ident.to_string(), key.to_string()), ty);
                }
            }
        }
        if let Item::Const(c) = item
            && c.attrs.iter().all(|a| a.path().is_ident("doc"))
            && ty(&c.ty).is_ok()
            && let Ok(val) = sc.expr(&c.expr)
        {
            sc.constants.insert(c.ident.to_string(), val);
        }
    }
    sc
}
pub fn translate(file: &syn::File, selected: &[String]) -> Result<String> {
    let sc = scope(file);
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    for item in &file.items {
        match item {
            Item::Fn(f) => {
                let n = f.sig.ident.to_string();
                if !selected.is_empty() && !selected.contains(&n) {
                    continue;
                }
                if !seen.insert(n.clone()) {
                    return Err(format!("ambiguous function {n}"));
                }
                out.push(sc.clone().function(f).map_err(|e| format!("{n}: {e}"))?);
            }
            Item::Const(c) if sc.constants.contains_key(&c.ident.to_string()) => {}
            _ if !selected.is_empty() => {}
            _ => {
                return Err(
                    "unsupported top-level item (select individual functions explicitly)".into(),
                );
            }
        }
    }
    for n in selected {
        if !seen.contains(n) {
            return Err(format!("missing function {n}"));
        }
    }
    if out.is_empty() {
        return Err("no functions selected".into());
    }
    Ok(out.join("\n\n"))
}
pub fn audit(file: &syn::File) -> Vec<(String, String)> {
    let sc = scope(file);
    file.items
        .iter()
        .filter_map(|item| {
            if let Item::Fn(f) = item {
                Some((
                    f.sig.ident.to_string(),
                    sc.clone()
                        .function(f)
                        .err()
                        .unwrap_or_else(|| "candidate".into()),
                ))
            } else {
                None
            }
        })
        .collect()
}
