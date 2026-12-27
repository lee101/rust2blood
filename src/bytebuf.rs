//! Dynamic representation of a single const usize parameter on byte stores.
//! A ring preserves both logical slices across wraparound. Merges check equal limits.
use quote::{ToTokens, quote};
use std::collections::BTreeMap;
use syn::{Expr, FnArg, ImplItem, Item, Pat, ReturnType, Stmt};
type R<T> = Result<T, String>;
fn tokens(x: impl ToTokens) -> String {
    x.to_token_stream().to_string().replace(' ', "")
}
fn id(p: &Pat) -> R<String> {
    if let Pat::Ident(i) = p
        && i.by_ref.is_none()
        && i.subpat.is_none()
        && super::ident(&i.ident.to_string())
    {
        Ok(i.ident.to_string())
    } else {
        Err("identifier expected".into())
    }
}
const RUNTIME: &str = r#"
priv struct RustByteDeque { data: Vec<u8>, front: u64, used: u64 }
impl std.Eq for RustByteDeque {
    fn eq(a: Self, b: Self) -> bool {
        if a.used != b.used { return false }
        for i in 0..a.used {
            if a.data[(a.front+i) % a.data.len()] != b.data[(b.front+i) % b.data.len()] { return false }
        }
        true
    }
}
priv fn RustByteDeque.len(d: RustByteDeque) -> u64 { d.used }
priv fn RustByteDeque.is_empty(d: RustByteDeque) -> bool { d.used == 0 }
priv fn RustByteDeque.first_len(d: RustByteDeque) -> u64 {
    let room = d.data.len() - d.front
    if d.used < room { d.used } else { room }
}
priv fn RustByteDeque.first(d: RustByteDeque) -> [u8] from { d } {
    d.data.view_range(d.front, d.front + d.first_len())
}
priv fn RustByteDeque.second(d: RustByteDeque) -> [u8] from { d } {
    d.data.view_range(0, d.used - d.first_len())
}
priv fn RustByteDeque.append_to(d: RustByteDeque, mut out: Vec<u8>) {
    out.push_bytes(d.first())
    out.push_bytes(d.second())
}
priv fn RustByteDeque.clear(mut d: RustByteDeque) {
    d.front = 0
    d.used = 0
}
priv fn RustByteDeque.drain_prefix(mut d: RustByteDeque, n: u64) {
    if n == d.used { d.clear(); return }
    d.front = (d.front + n) % d.data.len()
    d.used -= n
}
priv fn RustByteDeque.push_bytes(mut d: RustByteDeque, bytes: [u8]) {
    if bytes.len() == 0 { return }
    let length = d.used + bytes.len()
    if length > d.data.len() {
        if d.front == 0 && d.used == d.data.len() {
            d.data.push_bytes(bytes)
        } else {
            let live = Vec.with_capacity<u8>(length)
            d.append_to(mut live)
            live.push_bytes(bytes)
            d.data = move live
            d.front = 0
        }
    } else {
        let at = (d.front + d.used) % d.data.len()
        let room = d.data.len() - at
        let prefix = if bytes.len() < room { bytes.len() } else { room }
        d.data.copy_from_slice(at, bytes, 0, prefix)
        if prefix < bytes.len() { d.data.copy_from_slice(0, bytes, prefix, bytes.len()-prefix) }
    }
    d.used = length
}
"#;
#[derive(Clone)]
struct Lower {
    vars: BTreeMap<String, String>,
    constants: BTreeMap<String, String>,
    fields: BTreeMap<String, String>,
    methods: BTreeMap<String, bool>,
    functions: Vec<String>,
    suffixes: BTreeMap<String, (String, String)>,
    serial: u32,
}
impl Lower {
    fn expr(&self, e: &Expr) -> R<String> {
        let rec = |e: &Expr| self.expr(e);
        match e {
            Expr::Path(p) => self
                .vars
                .get(&tokens(p))
                .or_else(|| self.constants.get(&tokens(p)))
                .cloned()
                .ok_or_else(|| format!("unknown buffer name {}", tokens(p))),
            Expr::Lit(l) => match &l.lit {
                syn::Lit::Byte(b) => Ok(b.value().to_string()),
                syn::Lit::Int(i) if matches!(i.suffix(), "" | "usize") => {
                    Ok(i.base10_digits().into())
                }
                _ => Err("unsupported byte literal".into()),
            },
            Expr::Field(f) if self.fields.contains_key(&tokens(&f.member)) => {
                Ok(format!("{}.f_{}", rec(&f.base)?, tokens(&f.member)))
            }
            Expr::Binary(b)
                if matches!(
                    b.op,
                    syn::BinOp::Div(_)
                        | syn::BinOp::Eq(_)
                        | syn::BinOp::Add(_)
                        | syn::BinOp::Sub(_)
                ) =>
            {
                Ok(format!(
                    "({} {} {})",
                    rec(&b.left)?,
                    tokens(b.op),
                    rec(&b.right)?
                ))
            }
            Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => rec(&u.expr),
            Expr::Reference(r) if r.mutability.is_none() => {
                Ok(format!("{}.view_of()", rec(&r.expr)?))
            }
            Expr::Return(r) => Ok(format!(
                "return {}",
                rec(r.expr.as_ref().ok_or("empty return")?)?
            )),
            Expr::Assign(a) => Ok(format!("{} = {}", rec(&a.left)?, rec(&a.right)?)),
            Expr::Call(c) if c.args.len() == 1 => {
                let callee = tokens(&c.func);
                let arg = rec(&c.args[0])?;
                if callee == "Vec::with_capacity" {
                    Ok(format!("Vec.with_capacity<u8>({arg})"))
                } else if self.functions.contains(&callee) {
                    Ok(format!("{callee}({arg})"))
                } else {
                    Err(format!("unsupported buffer call {callee}"))
                }
            }
            Expr::MethodCall(m) if m.turbofish.is_none() => {
                let name = m.method.to_string();
                if name == "extend"
                    && m.args.len() == 1
                    && let Expr::MethodCall(copy) = &m.args[0]
                    && copy.method == "copied"
                    && copy.args.is_empty()
                    && copy.turbofish.is_none()
                    && let Expr::MethodCall(it) = &*copy.receiver
                    && it.method == "iter"
                    && it.args.is_empty()
                    && it.turbofish.is_none()
                {
                    return Ok(format!(
                        "{}.append_to(mut {})",
                        rec(&it.receiver)?,
                        rec(&m.receiver)?
                    ));
                }
                let x = rec(&m.receiver)?;
                let args = m.args.iter().map(rec).collect::<R<Vec<_>>>()?;
                match (name.as_str(), args.as_slice()) {
                    ("saturating_add" | "saturating_sub", [y]) => {
                        Ok(format!("std.u64.{name}({x}, {y})"))
                    }
                    ("len" | "is_empty" | "clear", []) => Ok(format!("{x}.{name}()")),
                    ("as_bytes", []) => Ok(x),
                    ("extend" | "extend_from_slice", [a]) => Ok(format!("{x}.push_bytes({a})")),
                    ("push", [a]) => Ok(format!("{x}.push_byte({a})")),
                    _ if self.methods.contains_key(&name) && x == "s" => {
                        Ok(format!("s.{name}({})", args.join(", ")))
                    }
                    _ => Err(format!("unsupported byte method {name}")),
                }
            }
            Expr::If(i) => {
                let cond = rec(&i.cond)?;
                let then = self.clone().block(&i.then_branch)?;
                let alt = if let Some((_, other)) = &i.else_branch {
                    let Expr::Block(b) = &**other else {
                        return Err("expected else block".into());
                    };
                    format!(" else {}", self.clone().block(&b.block)?)
                } else {
                    String::new()
                };
                Ok(format!("if {cond} {then}{alt}"))
            }
            _ => Err(format!("unsupported byte expression {}", tokens(e))),
        }
    }
    fn bind(&mut self, n: &str, value: String) -> String {
        self.serial += 1;
        let slot = format!("v_{n}_{}", self.serial);
        self.vars.insert(n.into(), slot.clone());
        format!("let {slot} = {value}")
    }
    fn tuple(&mut self, p: &syn::PatTuple, e: &Expr) -> R<String> {
        if p.elems.len() != 2 {
            return Err("expected pair".into());
        }
        let a = id(&p.elems[0])?;
        let b = id(&p.elems[1])?;
        let Expr::MethodCall(m) = e else {
            return Err("expected slice pair".into());
        };
        if m.method == "as_slices" && m.args.is_empty() && m.turbofish.is_none() {
            let x = self.expr(&m.receiver)?;
            let first = self.bind(&a, format!("{x}.first()"));
            let second = self.bind(&b, format!("{x}.second()"));
            return Ok(format!("{first}\n    {second}"));
        }
        if m.method == "unwrap_or"
            && let Expr::MethodCall(split) = &*m.receiver
            && split.method == "split_at_checked"
            && split.args.len() == 1
        {
            let r = &split.receiver;
            let at = &split.args[0];
            if tokens(e) != tokens(quote!(#r.split_at_checked(#at).unwrap_or((#r,&[])))) {
                return Err("unsupported split fallback".into());
            }
            let x = self.expr(r)?;
            let n = self.expr(at)?;
            let k = format!("cut_{}", self.serial);
            let first = self.bind(&a, format!("{x}[0..{k}]"));
            self.suffixes.insert(b.clone(), (x.clone(), k.clone()));
            self.vars.insert(b, format!("{x}[{k}..{x}.len()]"));
            return Ok(format!(
                "let {k} = if {n} < {x}.len() {{ {n} }} else {{ {x}.len() }}\n    {first}"
            ));
        }
        Err("unsupported byte tuple".into())
    }
    // Use an offset to
    // materialize the returned slice after either branch mutates the deque.
    fn drain_match(&mut self, n: &str, m: &syn::ExprMatch) -> R<String> {
        let Expr::MethodCall(check) = &*m.expr else {
            return Err("expected checked subtraction".into());
        };
        let x = &check.receiver;
        let Some(Expr::MethodCall(len)) = check.args.first() else {
            return Err("expected length".into());
        };
        let d = &len.receiver;
        let [_, some] = m.arms.as_slice() else {
            return Err("expected two arms".into());
        };
        let Pat::TupleStruct(p) = &some.pat else {
            return Err("expected Some".into());
        };
        let skip = p.elems.first().ok_or("expected binding")?;
        id(skip)?;
        let chunk = syn::Ident::new(n, proc_macro2::Span::call_site());
        let expected = quote!(match #x.checked_sub(#d.len()){
            None=>{#d.drain(..#x);#chunk}
            Some(#skip)=>{#d.clear();&#chunk[#skip..]}
        });
        if tokens(m) != tokens(expected) {
            return Err("unsupported checked subtraction match".into());
        }
        let x = self.expr(x)?;
        let d = self.expr(d)?;
        let src = self.vars.get(n).ok_or("missing source slice")?.clone();
        let step = format!("skip_{}", self.serial);
        let bind = self.bind(n, format!("{src}[{step}..{src}.len()]"));
        Ok(format!(
            "let {step} = std.u64.saturating_sub({x}, {d}.len())\n    if {x} < {d}.len() {{ {d}.drain_prefix({x}) }} else {{ {d}.clear() }}\n    {bind}"
        ))
    }
    fn local(&mut self, l: &syn::Local) -> R<String> {
        let init = l.init.as_ref().ok_or("uninitialized local")?;
        if init.diverge.is_some() {
            return Err("let else".into());
        }
        let e = &*init.expr;
        match &l.pat {
            Pat::Struct(p)
                if p.path.is_ident("Self")
                    && p.rest.is_none()
                    && p.fields.len() == self.fields.len() =>
            {
                let base = self.expr(e)?;
                let mut seen = std::collections::BTreeSet::new();
                for field in &p.fields {
                    let key = tokens(&field.member);
                    if !self.fields.contains_key(&key) || !seen.insert(key.clone()) {
                        return Err("invalid destructuring".into());
                    }
                    if matches!(&*field.pat, Pat::Wild(_)) {
                        continue;
                    }
                    self.vars.insert(id(&field.pat)?, format!("{base}.f_{key}"));
                }
                Ok(String::new())
            }
            Pat::Tuple(p) => self.tuple(p, e),
            Pat::Ident(_) => {
                let n = id(&l.pat)?;
                if let Expr::Match(m) = e {
                    return self.drain_match(&n, m);
                }
                if let Expr::If(i) = e
                    && let [
                        Stmt::Expr(Expr::Assign(a), Some(_)),
                        Stmt::Expr(empty, None),
                    ] = i.then_branch.stmts.as_slice()
                    && tokens(empty) == "&[]"
                {
                    let Some((_, other)) = &i.else_branch else {
                        return Err("expected alternate slice".into());
                    };
                    let Expr::Block(other) = &**other else {
                        return Err("expected block".into());
                    };
                    let [Stmt::Expr(Expr::MethodCall(call), None)] = other.block.stmts.as_slice()
                    else {
                        return Err("expected slice call".into());
                    };
                    if call.args.len() != 1
                        || !matches!(&call.args[0],Expr::Reference(r) if tokens(&r.expr)==tokens(&a.right))
                    {
                        return Err("incompatible slice sources".into());
                    }
                    let condition = self.expr(&i.cond)?;
                    let dst = self.expr(&a.left)?;
                    let src = self.expr(&a.right)?;
                    let fallback = self.expr(&Expr::MethodCall(call.clone()))?;
                    if self.methods.get(&call.method.to_string()) != Some(&true) {
                        return Err("expected suffix method".into());
                    }
                    let cut = format!("offset_{}", self.serial);
                    let view = self.bind(&n, format!("{src}.view_range({cut}, {src}.len())"));
                    return Ok(format!(
                        "let {cut} = if {condition} {{ {dst} = {src}.clone(); {src}.len() }} else {{ {fallback} }}\n    {view}"
                    ));
                }
                let v = self.expr(e)?;
                if let Expr::MethodCall(m) = e
                    && self.methods.get(&m.method.to_string()) == Some(&true)
                    && m.args.len() == 1
                {
                    let src = self.expr(&m.args[0])?;
                    let cut = format!("offset_{}", self.serial);
                    let view = self.bind(&n, format!("{src}[{cut}..{src}.len()]"));
                    return Ok(format!("let {cut} = {v}\n    {view}"));
                }
                Ok(self.bind(&n, v))
            }
            _ => Err("unsupported buffer binding".into()),
        }
    }
    fn block(&mut self, b: &syn::Block) -> R<String> {
        let mut lines = vec![];
        for stmt in &b.stmts {
            let line = match stmt {
                Stmt::Local(l) => self.local(l)?,
                Stmt::Expr(e, _) => self.expr(e)?,
                _ => return Err("unsupported buffer statement".into()),
            };
            if !line.is_empty() {
                lines.push(line)
            }
        }
        Ok(format!("{{\n    {}\n}}", lines.join("\n    ")))
    }
    fn function(mut self, owner: &str, f: &syn::ImplItemFn) -> R<String> {
        let sig = &f.sig;
        let receiver = sig.receiver().ok_or("missing receiver")?;
        if receiver.reference.is_none()
            || receiver.colon_token.is_some()
            || sig.asyncness.is_some()
            || sig.unsafety.is_some()
            || sig.abi.is_some()
            || sig.variadic.is_some()
            || sig.generics.where_clause.is_some()
            || sig
                .generics
                .params
                .iter()
                .any(|p| !matches!(p,syn::GenericParam::Lifetime(t) if t.bounds.is_empty()))
        {
            return Err("unsupported buffer signature".into());
        }
        let mut args = vec![format!(
            "{}s: {owner}",
            if receiver.mutability.is_some() {
                "mut "
            } else {
                ""
            }
        )];
        let mut inputs = vec![];
        let mut merge = None;
        for arg in sig.inputs.iter().skip(1) {
            let FnArg::Typed(a) = arg else {
                return Err("invalid input".into());
            };
            let n = id(&a.pat)?;
            let v = format!("a_{n}");
            if tokens(&a.ty) == "Self" && merge.is_none() {
                args.push(format!("move {v}: {owner}"));
                merge = Some(v.clone());
            } else if let syn::Type::Reference(r) = &*a.ty
                && r.mutability.is_none()
                && tokens(&r.elem) == "[u8]"
            {
                args.push(format!("{v}: [u8]"));
                inputs.push((v.clone(), r.lifetime.clone()));
            } else {
                return Err("unsupported buffer argument".into());
            }
            self.vars.insert(n, v);
        }
        let result = match &sig.output {
            ReturnType::Default => String::new(),
            ReturnType::Type(_, t) if tokens(t) == "usize" => " -> u64".into(),
            ReturnType::Type(_, t) if tokens(t) == "Vec<u8>" => " -> Vec<u8>".into(),
            ReturnType::Type(_, t)
                if let syn::Type::Reference(r) = &**t
                    && r.mutability.is_none()
                    && tokens(&r.elem) == "[u8]"
                    && r.lifetime.is_some()
                    && inputs.len() == 1
                    && r.lifetime == inputs[0].1 =>
            {
                if !matches!(f.vis, syn::Visibility::Inherited) {
                    return Err("public borrowed return".into());
                }
                " -> u64".into()
            }
            _ => return Err("unsupported buffer return type".into()),
        };
        let mut body = if self.methods.get(&sig.ident.to_string()) == Some(&true) {
            let mut b = f.block.clone();
            let Some(Stmt::Expr(Expr::Path(p), None)) = b.stmts.pop() else {
                return Err("expected suffix return".into());
            };
            let mut body = self.block(&b)?;
            let (src, cut) = self
                .suffixes
                .get(&tokens(p))
                .ok_or("expected split suffix")?;
            if src != &inputs[0].0 {
                return Err("suffix lifetime mismatch".into());
            }
            body.insert_str(body.len() - 1, &format!("    {cut}\n"));
            body
        } else {
            self.block(&f.block)?
        };
        let mut result = result;
        if let Some(arg) = merge {
            if !result.is_empty() {
                return Err("merge must return unit".into());
            }
            body.insert_str(
                1,
                &format!("\n    if s.limit != {arg}.limit {{ return false }}"),
            );
            body.insert_str(body.len() - 1, "    true\n");
            result = " -> bool".into();
        }
        let vis = if matches!(f.vis, syn::Visibility::Public(_)) {
            "pub"
        } else {
            "priv"
        };
        Ok(format!(
            "{vis} fn {owner}.{}({}){result} {body}\n",
            sig.ident,
            args.join(", ")
        ))
    }
}

pub fn translate(file: &syn::File, ns: &str) -> R<String> {
    struct Attributes(bool);
    impl<'a> syn::visit::Visit<'a> for Attributes {
        fn visit_attribute(&mut self, a: &'a syn::Attribute) {
            if !a.path().is_ident("doc") && !a.path().is_ident("derive") {
                self.0 = false
            }
        }
    }
    let mut attrs = Attributes(true);
    syn::visit::Visit::visit_file(&mut attrs, file);
    if !attrs.0 {
        return Err("conditional byte module".into());
    }
    let mut defs = vec![];
    let mut impls = vec![];
    let mut free = syn::File {
        attrs: vec![],
        items: vec![],
        shebang: None,
    };
    let mut functions = vec![];
    let mut imported = false;
    for item in &file.items {
        match item {
            Item::Use(u) if tokens(u) == "usestd::collections::VecDeque;" => imported = true,
            Item::Struct(s) => defs.push(s),
            Item::Impl(i) => impls.push(i),
            Item::Fn(f) => {
                functions.push(f.sig.ident.to_string());
                free.items.push(item.clone())
            }
            _ => return Err("unsupported byte module item".into()),
        }
    }
    let ([s], [block]) = (defs.as_slice(), impls.as_slice()) else {
        return Err("expected single byte record".into());
    };
    let Some(syn::GenericParam::Const(param)) = s.generics.params.first() else {
        return Err("expected const parameter".into());
    };
    let n = &param.ident;
    let owner = &s.ident;
    if !imported
        || !super::ident(&owner.to_string())
        || !super::ident(&n.to_string())
        || tokens(&s.generics) != tokens(quote!(<const #n:usize>))
        || tokens(&block.generics) != tokens(&s.generics)
        || s.generics.where_clause.is_some()
        || block.generics.where_clause.is_some()
        || block.trait_.is_some()
        || block.unsafety.is_some()
        || tokens(&block.self_ty) != tokens(quote!(#owner<#n>))
    {
        return Err("expected matching const usize byte store".into());
    }
    let mut default = false;
    let mut eq = false;
    for attr in &s.attrs {
        if attr.path().is_ident("derive") {
            let ds = attr
                .parse_args_with(
                    syn::punctuated::Punctuated::<syn::Ident, syn::Token![,]>::parse_terminated,
                )
                .map_err(|e| e.to_string())?;
            for d in ds {
                match d.to_string().as_str() {
                    "Default" => default = true,
                    "Eq" => eq = true,
                    "Debug" | "PartialEq" => {}
                    _ => return Err("unsupported byte derive".into()),
                }
            }
        }
    }
    if !default {
        return Err("expected derived default".into());
    }
    let mut state = Lower {
        vars: BTreeMap::from([("self".into(), "s".into())]),
        constants: BTreeMap::from([(n.to_string(), "s.limit".into())]),
        fields: BTreeMap::new(),
        methods: BTreeMap::new(),
        functions,
        suffixes: BTreeMap::new(),
        serial: 0,
    };
    let mut fields = vec!["limit: u64".to_owned()];
    let mut init = vec!["limit: limit".to_owned()];
    for f in &s.fields {
        let key = f.ident.as_ref().ok_or("named fields required")?.to_string();
        if !super::ident(&key) || !matches!(f.vis, syn::Visibility::Inherited) {
            return Err("expected private byte fields".into());
        }
        let (ty, val) = match tokens(&f.ty).as_str() {
            "usize" => ("u64", "0"),
            "Vec<u8>" => ("Vec<u8>", "[]"),
            "VecDeque<u8>" => (
                "RustByteDeque",
                "RustByteDeque { data: [], front: 0, used: 0 }",
            ),
            _ => return Err("unsupported byte field".into()),
        };
        fields.push(format!("f_{key}: {ty}"));
        init.push(format!("f_{key}: {val}"));
        state.fields.insert(key, ty.to_owned());
    }
    for item in &block.items {
        match item {
            ImplItem::Const(c)
                if tokens(&c.ty) == "usize" && matches!(c.vis, syn::Visibility::Inherited) =>
            {
                let value = state.expr(&c.expr)?;
                state
                    .constants
                    .insert(format!("Self::{}", c.ident), format!("({value})"));
            }
            ImplItem::Fn(f) => {
                state.methods.insert(f.sig.ident.to_string(),matches!(&f.sig.output,ReturnType::Type(_,t) if matches!(&**t,syn::Type::Reference(_))));
            }
            _ => return Err("unsupported byte member".into()),
        }
    }
    let mut code = rust2blood::translate_module(&free, ns)?;
    code += RUNTIME;
    let derive = if eq { "@derive(std.Eq)\n" } else { "" };
    code += &format!(
        "\n{derive}pub struct {owner} {{ {} }}\npub fn {owner}.default(limit: u64) -> {owner} {{ {owner} {{ {} }} }}\n",
        fields.join(", "),
        init.join(", ")
    );
    for item in &block.items {
        if let ImplItem::Fn(f) = item {
            code += &state
                .clone()
                .function(&owner.to_string(), f)
                .map_err(|e| format!("{}: {e}", f.sig.ident))?;
        }
    }
    Ok(code)
}

#[test]
fn const_store_bounds_and_unsupported_inputs() {
    let src = "use std::collections::VecDeque;
        #[derive(Default,PartialEq,Eq)]pub struct Store<const N:usize>{q:VecDeque<u8>,n:usize}
        impl<const N:usize> Store<N>{
            const HALF:usize=N/2;
            pub fn capacity(&self)->usize{Self::HALF}
            pub fn merge(&mut self,other:Self){self.n=self.n.saturating_add(other.n);}
        }";
    let lower = |s: &str| translate(&syn::parse_file(s).unwrap(), "demo");
    let out = lower(src).unwrap();
    assert!(out.contains("s.limit / 2"));
    assert!(out.contains("s.limit != a_other.limit"));
    for (a, b) in [
        ("VecDeque<u8>", "VecDeque<u16>"),
        ("Store<N>", "Store<1>"),
        ("#[derive(Default,PartialEq,Eq)]", "#[derive(Debug)]"),
        ("pub fn capacity", "#[cfg(windows)] pub fn capacity"),
        ("self.n=self.n.saturating_add(other.n);", "external();"),
    ] {
        assert!(lower(&src.replace(a, b)).is_err(), "{b}");
    }
}
