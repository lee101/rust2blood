//! Module lowering for synchronous code. All non-test definitions must translate.
use super::*;
use syn::parse::Parser;
use syn::{Fields, GenericArgument, ImplItem, Member, PathArguments};

fn module_type(t: &Type, types: &BTreeSet<String>) -> Result<String> {
    if let Ok(n) = ty(t) {
        return Ok(n);
    }
    match t {
        Type::Path(p) if p.path.segments.len() == 1 => {
            let s = &p.path.segments[0];
            let n = s.ident.to_string();
            match (&s.arguments, n.as_str()) {
                (PathArguments::None, "Duration") => Ok("std.time.Duration".into()),
                (PathArguments::None, "String") => Ok("str".into()),
                (PathArguments::None, "i64" | "u32" | "i32" | "u8" | "u16" | "f64") => Ok(n),
                (PathArguments::None, _) if types.contains(&n) => Ok(n),
                (PathArguments::AngleBracketed(a), "Option" | "Vec" | "Range")
                    if a.args.len() == 1 =>
                {
                    let GenericArgument::Type(inner) = &a.args[0] else {
                        return Err("type argument".into());
                    };
                    let it = module_type(inner, types)?;
                    if n == "Range" && it == "u64" {
                        Ok("RustU64Range".into())
                    } else if n != "Range" {
                        Ok(format!("{n}<{it}>"))
                    } else {
                        Err("range bounds".into())
                    }
                }
                _ => Err(format!("unsupported named type {n}")),
            }
        }
        Type::Tuple(t) if t.elems.len() > 1 => Ok(format!(
            "({})",
            t.elems
                .iter()
                .map(|x| module_type(x, types))
                .collect::<Result<Vec<_>>>()?
                .join(", ")
        )),
        _ => Err("unsupported module type".into()),
    }
}

fn quoted(s: &str) -> String {
    format!("{:?}", s.replace('$', "$$"))
}

impl Scope {
    fn arg(&self, e: &Expr) -> Result<String> {
        let a = self.expr(e)?;
        Ok(a.strip_suffix(".clone()").unwrap_or(&a).to_owned())
    }
    fn bind(&mut self, p: &Pat) -> Result<String> {
        match p {
            Pat::Ident(i) if i.by_ref.is_none() && i.subpat.is_none() => {
                let k = i.ident.to_string();
                if !self.locals.insert(k.clone()) {
                    return Err(format!("shadowing {k}"));
                }
                Ok(format!("v_{k}"))
            }
            Pat::Tuple(t) => Ok(format!(
                "({})",
                t.elems
                    .iter()
                    .map(|p| self.bind(p))
                    .collect::<Result<Vec<_>>>()?
                    .join(", ")
            )),
            Pat::TupleStruct(s) if s.path.is_ident("Some") && s.elems.len() == 1 => {
                Ok(format!(".Some({})", self.bind(&s.elems[0])?))
            }
            _ => Err("unsupported local pattern".into()),
        }
    }
    pub(super) fn statements(&mut self, b: &Block) -> Result<String> {
        let mut lines = vec![];
        for s in &b.stmts {
            match s {
                Stmt::Item(Item::Const(c))
                    if let Expr::Reference(r) = &*c.expr
                        && let Expr::Array(arr) = &*r.expr =>
                {
                    let values = arr
                        .elems
                        .iter()
                        .map(|x| match x {
                            Expr::Lit(l) if matches!(l.lit, Lit::Str(_)) => self.expr(x),
                            _ => Err("expected literal string array".into()),
                        })
                        .collect::<Result<Vec<_>>>()?;
                    self.arrays.insert(c.ident.to_string(), values);
                }
                Stmt::Local(l) if l.attrs.is_empty() => {
                    let init = l.init.as_ref().ok_or("uninitialized binding")?;
                    let rhs = self.expr(&init.expr)?;
                    let otherwise = if let Some((_, other)) = &init.diverge {
                        format!(" else {}", self.expr(other)?)
                    } else {
                        String::new()
                    };
                    let pattern = self.bind(&l.pat)?;
                    lines.push(format!("let {pattern} = {rhs}{otherwise}"));
                }
                Stmt::Expr(e, _) => lines.push(self.expr(e)?),
                _ => return Err("unsupported module statement".into()),
            }
        }
        Ok(format!(
            "{{\n{}\n}}",
            lines
                .join("\n")
                .lines()
                .map(|l| format!("    {l}"))
                .collect::<Vec<_>>()
                .join("\n")
        ))
    }
    pub(super) fn extended(&self, e: &Expr) -> Result<String> {
        match e {
            Expr::Lit(s) if let Lit::Str(v) = &s.lit => Ok(quoted(&v.value())),
            Expr::Path(p) if p.path.is_ident("None") => Ok(".None".into()),
            Expr::Reference(r) if r.mutability.is_none() => self.expr(&r.expr),
            Expr::Unary(u) if matches!(u.op, syn::UnOp::Not(_)) => {
                Ok(format!("!{}", self.expr(&u.expr)?))
            }
            Expr::Field(f) if let Member::Named(n) = &f.member => {
                Ok(format!("{}.{}", self.arg(&f.base)?, n))
            }
            Expr::Return(r) => Ok(format!(
                "return {}",
                self.expr(r.expr.as_ref().ok_or("empty return")?)?
            )),
            Expr::Continue(c) if c.label.is_none() => Ok("continue".into()),
            Expr::Assign(a) if let Expr::Path(_) = &*a.left => {
                Ok(format!("{} = {}", self.arg(&a.left)?, self.expr(&a.right)?))
            }
            Expr::Range(r) if matches!(r.limits, syn::RangeLimits::HalfOpen(_)) => Ok(format!(
                "RustU64Range {{ start: {}, end: {} }}",
                self.expr(r.start.as_ref().ok_or("open range")?)?,
                self.expr(r.end.as_ref().ok_or("open range")?)?
            )),
            Expr::Index(i)
                if let Expr::Range(r) = &*i.index
                    && matches!(r.limits, syn::RangeLimits::HalfOpen(_)) =>
            {
                let a = self.arg(&i.expr)?;
                let lo = r
                    .start
                    .as_ref()
                    .map(|e| self.expr(e))
                    .transpose()?
                    .unwrap_or("0".into());
                let hi = r
                    .end
                    .as_ref()
                    .map(|e| self.expr(e))
                    .transpose()?
                    .unwrap_or_else(|| format!("{a}.len()"));
                Ok(format!("{a}[{lo}..{hi}].clone()"))
            }
            Expr::Struct(s)
                if s.rest.is_none()
                    && s.path
                        .get_ident()
                        .is_some_and(|n| self.types.contains(&n.to_string())) =>
            {
                let mut fields = vec![];
                for f in &s.fields {
                    let Member::Named(n) = &f.member else {
                        return Err("unnamed field".into());
                    };
                    fields.push(format!("{n}: {}", self.expr(&f.expr)?))
                }
                Ok(format!(
                    "{} {{ {} }}",
                    s.path.get_ident().unwrap(),
                    fields.join(", ")
                ))
            }
            Expr::Call(c) if let Expr::Path(p) = &*c.func => {
                let id = p
                    .path
                    .segments
                    .iter()
                    .map(|s| s.ident.to_string())
                    .collect::<Vec<_>>()
                    .join("::");
                let fun = match id.as_str() {
                    "Some" if c.args.len() == 1 => ".Some",
                    "String::with_capacity" if c.args.len() == 1 => "std.text.with_capacity",
                    n if self.functions.contains(n) => n,
                    _ => return Err(format!("unresolved call {id}")),
                };
                Ok(format!(
                    "{fun}({})",
                    c.args
                        .iter()
                        .map(|x| self.arg(x))
                        .collect::<Result<Vec<_>>>()?
                        .join(", ")
                ))
            }
            Expr::MethodCall(m) if m.turbofish.is_none() => {
                let n = m.method.to_string();
                if n == "unwrap_or"
                    && m.args.len() == 1
                    && let Expr::Call(c) = &*m.receiver
                    && let Expr::Path(p) = &*c.func
                    && p.path.segments.len() == 2
                    && p.path.segments[0].ident == "u64"
                    && p.path.segments[1].ident == "try_from"
                    && c.args.len() == 1
                    && let Expr::Path(d) = &m.args[0]
                    && d.path.segments.len() == 2
                    && d.path.segments[0].ident == "u64"
                    && d.path.segments[1].ident == "MAX"
                {
                    // Only identity conversions of a known u64-returning local function.
                    if let Expr::Call(inner) = &c.args[0]
                        && let Expr::Path(callee) = &*inner.func
                        && callee
                            .path
                            .get_ident()
                            .is_some_and(|s| self.unsigned.contains(&s.to_string()))
                    {
                        return self.expr(&c.args[0]);
                    }
                }
                if m.args.len() == 1 {
                    if n == "contains"
                        && let Expr::Path(p) = &*m.receiver
                        && let Some(id) = p.path.get_ident()
                        && let Some(values) = self.arrays.get(&id.to_string())
                        && let Expr::Reference(r) = &m.args[0]
                        && matches!(&*r.expr, Expr::Path(_))
                    {
                        let v = self.arg(&r.expr)?;
                        return Ok(values
                            .iter()
                            .fold("false".to_string(), |a, b| format!("({a} || {v} == {b})")));
                    }
                    if n == "any"
                        && let Expr::MethodCall(it) = &*m.receiver
                        && it.method == "iter"
                        && it.args.is_empty()
                        && let Expr::Path(p) = &*it.receiver
                        && let Some(id) = p.path.get_ident()
                        && let Some(values) = self.arrays.get(&id.to_string())
                        && let Expr::Closure(cl) = &m.args[0]
                        && cl.inputs.len() == 1
                        && let Pat::Ident(param) = &cl.inputs[0]
                        && let Expr::MethodCall(call) = &*cl.body
                        && (call.method == "starts_with" || call.method == "ends_with")
                        && matches!(&*call.receiver, Expr::Path(_))
                        && call.args.len() == 1
                        && let Expr::Path(a) = &call.args[0]
                        && a.path.is_ident(&param.ident)
                    {
                        let v = self.arg(&call.receiver)?;
                        return Ok(values.iter().fold("false".to_string(), |a, b| {
                            format!("({a} || {v}.{}({b}))", call.method)
                        }));
                    }
                }
                let a = self.arg(&m.receiver)?;
                match (n.as_str(), m.args.len()) {
                    ("starts_with" | "ends_with" | "trim_end_matches", 1) => {
                        let val = match &m.args[0] {
                            Expr::Lit(l) if let Lit::Char(c) = &l.lit => {
                                quoted(&c.value().to_string())
                            }
                            x => self.arg(x)?,
                        };
                        if n == "trim_end_matches" {
                            Ok(format!("rust_trim_end({a}, {val})"))
                        } else {
                            Ok(format!("{a}.{n}({val})"))
                        }
                    }
                    ("as_millis", 0) => Ok(format!("({a}.ns / 1000000)")),
                    ("to_string", 0) => Ok(format!("{a}.clone()")),
                    ("is_empty", 0) => Ok(format!("{a}.is_empty()")),
                    (
                        "floor_char_boundary" | "push_str" | "ceil_char_boundary" | "checked_sub",
                        1,
                    ) => {
                        let b = self.arg(&m.args[0])?;
                        Ok(match n.as_str() {
                            "push_str" => format!("{a}.push({b})"),
                            "ceil_char_boundary" => format!("rust_ceil_boundary({a}, {b})"),
                            "checked_sub" => format!("rust_checked_sub({a}, {b})"),
                            _ => format!("{a}.floor_char_boundary({b})"),
                        })
                    }
                    ("len_utf8", 0) => Ok(format!("rust_utf8_width({a})")),
                    _ if self.methods.contains(&n) => Ok(format!(
                        "{a}.{n}({})",
                        m.args
                            .iter()
                            .map(|x| self.arg(x))
                            .collect::<Result<Vec<_>>>()?
                            .join(", ")
                    )),
                    _ => Err(format!("unsupported method {n}")),
                }
            }
            Expr::If(i) if i.else_branch.is_none() => Ok(format!(
                "if {} {}",
                self.expr(&i.cond)?,
                self.clone().statements(&i.then_branch)?
            )),
            Expr::ForLoop(f)
                if f.label.is_none()
                    && let Expr::MethodCall(m) = &*f.expr
                    && m.method == "char_indices"
                    && m.args.is_empty()
                    && let Pat::Tuple(t) = &*f.pat
                    && t.elems.len() == 2 =>
            {
                let mut child = self.clone();
                let idx = child.bind(&t.elems[0])?;
                let ch = child.bind(&t.elems[1])?;
                let text = self.arg(&m.receiver)?;
                let body = child.statements(&f.body)?;
                Ok(format!(
                    "let offset_{idx}: u64 = 0\nfor {ch} in {text}.chars() {{\n    let {idx} = offset_{idx}\n    offset_{idx} += rust_utf8_width({ch})\n{}",
                    &body[2..]
                ))
            }
            Expr::Macro(m) if m.mac.path.is_ident("format") => {
                let args = syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated
                    .parse2(m.mac.tokens.clone())
                    .map_err(|e| e.to_string())?;
                let mut args = args.iter();
                let Some(Expr::Lit(lit)) = args.next() else {
                    return Err("expected literal format".into());
                };
                let Lit::Str(fmt) = &lit.lit else {
                    return Err("expected format string".into());
                };
                let fmt = fmt.value();
                let mut out = String::new();
                let mut rest = fmt.as_str();
                while let Some((before, tail)) = rest.split_once('{') {
                    let (placeholder, after) = tail.split_once('}').ok_or("invalid format")?;
                    if before.contains('}') {
                        return Err("unmatched brace".into());
                    }
                    let (key, spec) = placeholder.split_once(':').unwrap_or((placeholder, ""));
                    let val = if key.is_empty() {
                        self.arg(args.next().ok_or("missing format argument")?)?
                    } else if self.locals.contains(key) {
                        format!("v_{key}")
                    } else {
                        return Err("unresolved format argument".into());
                    };
                    let formatted = match spec {
                        "" => val,
                        "02" => format!("rust_pad_two({val})"),
                        ".2" => format!("std.text.fmt_f64_fixed_ties_even({val}, 2)"),
                        _ => return Err(format!("unsupported format {spec}")),
                    };
                    out.push_str(&before.replace('$', "$$"));
                    out.push_str(&format!("${{{formatted}}}"));
                    rest = after;
                }
                if rest.contains('}') || args.next().is_some() {
                    return Err("invalid format".into());
                }
                out.push_str(&rest.replace('$', "$$"));
                Ok(format!("{out:?}"))
            }
            _ => Err("unsupported module expression".into()),
        }
    }
    fn definition(mut self, s: &syn::Signature, b: &Block, owner: Option<&str>) -> Result<String> {
        if s.asyncness.is_some()
            || s.unsafety.is_some()
            || s.variadic.is_some()
            || s.abi.is_some()
            || !s.generics.params.is_empty()
            || s.generics.where_clause.is_some()
        {
            return Err("unsupported function signature".into());
        }
        let mut args = vec![];
        for a in &s.inputs {
            match a {
                FnArg::Receiver(r) if r.reference.is_some() && r.mutability.is_none() => {
                    args.push(format!("v_self: {}", owner.ok_or("receiver")?));
                    self.locals.insert("self".into());
                }
                FnArg::Typed(a) => {
                    let key = name(&a.pat)?;
                    let t = module_type(&a.ty, &self.types)?;
                    if t == "str" {
                        self.borrowed_strings.insert(key.clone());
                    }
                    self.locals.insert(key.clone());
                    args.push(format!("v_{key}: {t}"))
                }
                _ => return Err("unsupported argument".into()),
            }
        }
        let result = match &s.output {
            ReturnType::Type(_, t) => format!(" -> {}", module_type(t, &self.types)?),
            _ => String::new(),
        };
        let prefix = owner.map(|o| format!("{o}.")).unwrap_or_default();
        Ok(format!(
            "pub fn {prefix}{}({}){result} {}",
            s.ident,
            args.join(", "),
            self.statements(b)?
        ))
    }
}

pub fn translate_module(file: &syn::File, ns: &str) -> Result<String> {
    struct AttributeCheck(Option<String>);
    impl<'a> syn::visit::Visit<'a> for AttributeCheck {
        fn visit_attribute(&mut self, a: &'a syn::Attribute) {
            if ![
                "doc", "inline", "must_use", "allow", "warn", "deny", "forbid", "cold",
            ]
            .iter()
            .any(|n| a.path().is_ident(n))
            {
                self.0 = Some("conditional or macro attribute".into());
            }
        }
        fn visit_item_mod(&mut self, m: &'a syn::ItemMod) {
            if m.ident != "tests" {
                syn::visit::visit_item_mod(self, m);
            }
        }
    }
    let mut check = AttributeCheck(None);
    syn::visit::Visit::visit_file(&mut check, file);
    if let Some(err) = check.0 {
        return Err(err);
    }
    let mut sc = scope(file);
    sc.full = true;
    for item in &file.items {
        match item {
            Item::Struct(s) => {
                sc.types.insert(s.ident.to_string());
            }
            Item::Fn(f) => {
                sc.functions.insert(f.sig.ident.to_string());
                if let ReturnType::Type(_, t) = &f.sig.output
                    && ty(t).as_deref() == Ok("u64")
                {
                    sc.unsigned.insert(f.sig.ident.to_string());
                }
            }
            Item::Impl(i) => {
                for m in &i.items {
                    if let ImplItem::Fn(f) = m {
                        sc.methods.insert(f.sig.ident.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    let mut defs = vec![];
    for item in &file.items {
        match item {
            Item::Use(u) if matches!(&u.tree,syn::UseTree::Path(p) if p.ident=="std" && matches!(&*p.tree,syn::UseTree::Path(q) if q.ident=="time"&& matches!(&*q.tree,syn::UseTree::Name(n) if n.ident=="Duration"))) =>
                {}
            Item::Use(u) if matches!(&u.tree,syn::UseTree::Path(p) if p.ident=="std" && matches!(&*p.tree,syn::UseTree::Path(q) if q.ident=="ops"&& matches!(&*q.tree,syn::UseTree::Name(n) if n.ident=="Range"))) =>
                {}
            Item::Mod(m)
                if m.ident == "tests"
                    && m.attrs.iter().any(|a| {
                        a.path().is_ident("cfg")
                            && a.parse_args::<syn::Ident>().is_ok_and(|n| n == "test")
                    }) => {}
            Item::Const(c) if sc.constants.contains_key(&c.ident.to_string()) => {}
            Item::Struct(s)
                if s.generics.params.is_empty() && matches!(&s.fields, Fields::Named(_)) =>
            {
                let mut fields = vec![];
                for f in &s.fields {
                    fields.push(format!(
                        "pub {}: {}",
                        f.ident.as_ref().unwrap(),
                        module_type(&f.ty, &sc.types)?
                    ))
                }
                defs.push(format!(
                    "pub struct {} {{ {} }}",
                    s.ident,
                    fields.join(", ")
                ))
            }
            Item::Fn(f) => defs.push(
                sc.clone()
                    .definition(&f.sig, &f.block, None)
                    .map_err(|e| format!("{}: {e}", f.sig.ident))?,
            ),
            Item::Impl(i) if i.trait_.is_none() && i.generics.params.is_empty() => {
                let owner = module_type(&i.self_ty, &sc.types)?;
                for m in &i.items {
                    let ImplItem::Fn(f) = m else {
                        return Err("unsupported impl item".into());
                    };
                    defs.push(sc.clone().definition(&f.sig, &f.block, Some(&owner))?)
                }
            }
            Item::Use(_) => return Err("unresolved import".into()),
            Item::Mod(_) => return Err("external or nested module".into()),
            Item::Enum(_) => return Err("enum".into()),
            Item::Trait(_) => return Err("trait".into()),
            Item::Macro(_) => return Err("item macro".into()),
            _ => return Err("unsupported module item".into()),
        }
    }
    let mut out = format!("namespace {ns}\n\n{}\n", defs.join("\n\n"));
    for (symbol, definition) in [
        (
            "rust_trim_end",
            r#"priv fn rust_trim_end(s: str, suffix: str) -> str {
    let end = s.len()
    while !suffix.is_empty() && s[0..end].ends_with(suffix) {
        end -= suffix.len()
    }
    s[0..end].clone()
}"#,
        ),
        (
            "rust_pad_two",
            r#"priv fn rust_pad_two(n: i64) -> str {
    if n >= 0 && n < 10 { "0$n" } else { "$n" }
}"#,
        ),
        (
            "RustU64Range",
            "@derive(Copy) pub struct RustU64Range { pub start: u64, pub end: u64 }",
        ),
        (
            "rust_ceil_boundary",
            "priv fn rust_ceil_boundary(s: str, at: u64) -> u64 {\n    let i = if at > s.len() { s.len() } else { at }\n    while i < s.len() && !s.is_char_boundary(i) { i += 1 }\n    i\n}",
        ),
        (
            "rust_utf8_width",
            "priv fn rust_utf8_width(c: u32) -> u64 {\n    if c < 128 { 1 } else if c < 2048 { 2 } else if c < 65536 { 3 } else { 4 }\n}",
        ),
        (
            "rust_checked_sub",
            "priv fn rust_checked_sub(a: u64, b: u64) -> Option<u64> {\n    if a < b { .None } else { .Some(a - b) }\n}",
        ),
    ] {
        if out.contains(symbol) {
            out.push_str(&format!("\n{definition}\n"));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn compile(src: &str) -> Result<String> {
        translate_module(&syn::parse_file(src).unwrap(), "fixture")
    }
    #[test]
    fn never_drop_production_conditions() {
        for source in [
            "#[cfg(unix)] fn id(x:usize)->usize{x}",
            "struct S { #[cfg(test)] t: bool }",
            "fn f(){ #[cfg(feature=\"flag\")] return; }",
            "unsafe fn f(){}",
            "async fn f(){}",
            "mod tests { fn main(){} }",
        ] {
            assert!(compile(source).is_err(), "{source}");
        }
    }
    #[test]
    fn translate_method_and_exclude_tests() {
        let out=compile("struct Token { size: usize } impl Token { fn size(&self)->usize{ self.size } } #[cfg(test)] mod tests { use super::*; }").unwrap();
        assert!(out.contains("pub fn Token.size(v_self: Token) -> u64"));
        assert!(!out.contains("tests"));
    }
}
