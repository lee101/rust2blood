//! Module lowering for synchronous code. All non-test definitions must translate.
use super::*;
use syn::parse::Parser;
use syn::{Fields, GenericArgument, ImplItem, Member, PathArguments};

pub(super) fn module_type(
    t: &Type,
    types: &BTreeSet<String>,
    owner: Option<&str>,
) -> Result<String> {
    if let Ok(n) = ty(t) {
        return Ok(n);
    }
    match t {
        Type::Reference(r)
            if r.mutability.is_none()
                && matches!(&*r.elem,Type::Slice(s) if matches!(&*s.elem,Type::Path(p) if p.path.is_ident("u8"))) =>
        {
            Ok("[u8]".into())
        }
        Type::Reference(r)
            if r.mutability.is_none()
                && let Type::Slice(sl) = &*r.elem
                && matches!(&*sl.elem,Type::Path(p) if p.path.is_ident("String")) =>
        {
            Ok("Vec<str>".into())
        }
        Type::Path(p) if p.path.segments.len() == 1 => {
            let s = &p.path.segments[0];
            let n = s.ident.to_string();
            match (&s.arguments, n.as_str()) {
                (PathArguments::None, "Self") => {
                    owner.map(str::to_owned).ok_or("Self outside impl".into())
                }
                (PathArguments::None, "Command") if types.contains("std::process::Command") => {
                    Ok("std.sys.RawCommand".into())
                }
                (PathArguments::None, "Duration") => Ok("std.time.Duration".into()),
                (PathArguments::None, "char") => Ok("u32".into()),
                (PathArguments::None, "String") => Ok("str".into()),
                (PathArguments::None, "i64" | "u32" | "i32" | "u8" | "u16" | "f32" | "f64") => Ok(n),
                (PathArguments::None, _) if types.contains(&n) => Ok(n),
                (PathArguments::AngleBracketed(a),"BTreeSet") if a.args.len()==1&&matches!(&a.args[0],GenericArgument::Type(Type::Path(t)) if t.path.is_ident("String"))=>Ok("Map<str, bool>".into()),
                (PathArguments::AngleBracketed(a), "BTreeMap") if a.args.len()==2 && a.args.iter().all(|a|matches!(a,GenericArgument::Type(Type::Path(t)) if t.path.is_ident("String")))=>Ok("Map<str, str>".into()),
                (PathArguments::AngleBracketed(a), "Result") if a.args.len() == 2 => {
                    let (GenericArgument::Type(value), GenericArgument::Type(error)) =
                        (&a.args[0], &a.args[1])
                    else {
                        return Err("expected result types".into());
                    };
                    Ok(format!(
                        "Result<{}, {}>",
                        module_type(value, types, owner)?,
                        module_type(error, types, owner)?
                    ))
                }
                (PathArguments::AngleBracketed(a), "Option" | "Vec" | "Range")
                    if a.args.len() == 1 =>
                {
                    let GenericArgument::Type(inner) = &a.args[0] else {
                        return Err("type argument".into());
                    };
                    let it = module_type(inner, types, owner)?;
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
        Type::ImplTrait(bounds)
            if quote::ToTokens::to_token_stream(bounds)
                .to_string()
                .replace(' ', "")
                == "implExactSizeIterator<Item=&str>" =>
        {
            Ok("Vec<str>".into())
        }
        Type::ImplTrait(bounds)
            if types.contains("std::ffi::OsStr")
                && bounds.bounds.len() == 1
                && matches!(bounds.bounds.first(),Some(syn::TypeParamBound::Trait(b)) if b.path.segments.len()==1 && b.path.segments[0].ident=="AsRef" && matches!(&b.path.segments[0].arguments,PathArguments::AngleBracketed(a) if a.args.len()==1 && matches!(&a.args[0],GenericArgument::Type(Type::Path(p)) if p.path.is_ident("OsStr")))) =>
        {
            Ok("[u8]".into())
        }
        Type::Tuple(t) if t.elems.is_empty() => Ok("()".into()),
        Type::Tuple(t) if t.elems.len() > 1 => Ok(format!(
            "({})",
            t.elems
                .iter()
                .map(|x| module_type(x, types, owner))
                .collect::<Result<Vec<_>>>()?
                .join(", ")
        )),
        _ => Err("unsupported module type".into()),
    }
}

pub(super) fn string_constants(
    file: &syn::File,
    sc: &mut Scope,
) -> Result<BTreeMap<String, String>> {
    let mut strings = BTreeMap::new();
    for item in &file.items {
        if let Item::Const(c) = item
            && c.attrs.iter().all(|a| a.path().is_ident("doc"))
            && ty(&c.ty).as_deref() == Ok("str")
            && let Expr::Lit(l) = &*c.expr
            && l.attrs.is_empty()
            && let Lit::Str(value) = &l.lit
        {
            let name = c.ident.to_string();
            if strings
                .insert(name.clone(), quoted(&value.value()))
                .is_some()
            {
                return Err("duplicate string constant".into());
            }
            sc.constants.insert(name, quoted(&value.value()));
        }
    }
    Ok(strings)
}

fn quoted(s: &str) -> String {
    format!("{:?}", s.replace('$', "$$"))
}

impl Scope {
    pub(super) fn variant(&self, path: &syn::Path) -> Result<(String, String)> {
        if path.leading_colon.is_some()
            || path.segments.len() != 2
            || path.segments.iter().any(|s| !s.arguments.is_none())
        {
            return Err("unsupported variant path".into());
        }
        let mut name = path.segments[0].ident.to_string();
        if name == "Self" {
            name = self
                .owner
                .as_deref()
                .ok_or("Self outside impl")?
                .split('<')
                .next()
                .unwrap()
                .to_owned();
        }
        let variant = path.segments[1].ident.to_string();
        if !self
            .variants
            .get(&name)
            .is_some_and(|vs| vs.contains(&variant))
        {
            return Err(format!("unresolved variant {name}::{variant}"));
        }
        Ok((name, variant))
    }

    pub(super) fn infer(&self, e: &Expr) -> Option<&str> {
        match e {
            Expr::Field(f) if let Member::Named(n) = &f.member => {
                let record = if matches!(&*f.base,Expr::Path(p) if p.path.is_ident("self")) {
                    self.owner.as_deref()?.split('<').next()?
                } else {
                    self.infer(&f.base)?.split('<').next()?
                };
                self.field_types
                    .get(&(record.to_owned(), n.to_string()))
                    .map(String::as_str)
            }
            Expr::Path(p) => self
                .local_types
                .get(&p.path.get_ident()?.to_string())
                .map(String::as_str),
            Expr::Call(c) if let Some(place) = Self::take_place(c) => self.infer(place),
            Expr::Call(c) if matches!(&*c.func,Expr::Path(p) if p.path.segments.len()==2 && p.path.segments[0].ident=="String" && matches!(p.path.segments[1].ident.to_string().as_str(), "new" | "from" | "with_capacity")) => {
                Some("str")
            }
            Expr::Call(c)
                if let Expr::Path(p) = &*c.func
                    && p.path.segments.len() == 2
                    && p.path.segments[1].ident == "new" =>
            {
                let ty = p.path.segments[0].ident.to_string();
                if ty == "BTreeSet" {
                    return Some("Map<str, bool>");
                }
                if ty == "BTreeMap" {
                    return Some("Map<str, str>");
                }
                if self
                    .associated
                    .get(&(ty.clone(), "new".to_owned()))
                    .is_some_and(|sig| sig.returns_self)
                {
                    self.types.get(&ty).map(String::as_str)
                } else {
                    None
                }
            }
            Expr::Cast(c) if matches!(&*c.ty,Type::Path(t) if t.path.is_ident("i32")) => {
                Some("i32")
            }
            Expr::Paren(p) => self.infer(&p.expr),
            Expr::Lit(l) if matches!(l.lit, Lit::Bool(_)) => Some("bool"),
            Expr::Unary(u) if matches!(u.op, syn::UnOp::Not(_)) => self.infer(&u.expr),
            Expr::Binary(b)
                if matches!(
                    b.op,
                    BinOp::Eq(_)
                        | BinOp::Ne(_)
                        | BinOp::Lt(_)
                        | BinOp::Le(_)
                        | BinOp::Gt(_)
                        | BinOp::Ge(_)
                        | BinOp::And(_)
                        | BinOp::Or(_)
                ) =>
            {
                Some("bool")
            }
            Expr::Binary(b) => self.infer(&b.left).or_else(|| self.infer(&b.right)),
            Expr::If(i) => match i.then_branch.stmts.last()? {
                Stmt::Expr(e, None) => self.infer(e),
                _ => None,
            },
            Expr::MethodCall(m) => match m.method.to_string().as_str() {
                "strip_prefix" | "strip_suffix" if self.infer(&m.receiver) == Some("str") => {
                    Some("Option<str>")
                }
                "or_else" if self.infer(&m.receiver) == Some("Option<str>") => Some("Option<str>"),
                "unwrap_or" if self.infer(&m.receiver) == Some("Option<str>") => Some("str"),
                "len" | "len_utf8" => "u64".into(),
                "saturating_mul" | "saturating_sub" | "saturating_add" | "max" | "min" => {
                    self.infer(&m.receiver)
                }
                "trim" | "trim_matches" | "trim_end" | "trim_end_matches" | "to_string" => {
                    Some("str")
                }
                _ => None,
            },
            _ => None,
        }
    }
    pub(super) fn arg(&self, e: &Expr) -> Result<String> {
        let a = self.expr(e)?;
        Ok(a.strip_suffix(".clone()").unwrap_or(&a).to_owned())
    }
    fn bind_scalar(&mut self, p: &Pat) -> Result<String> {
        let binding = self.bind(p)?;
        if let Pat::Ident(i) = p {
            self.local_types.insert(i.ident.to_string(), "u32".into());
        }
        Ok(binding)
    }

    pub(super) fn bind(&mut self, p: &Pat) -> Result<String> {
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
    fn print(&self, m: &syn::Macro) -> Result<String> {
        let Some(id) = m.path.get_ident() else {
            return Err("qualified output macro".into());
        };
        if id != "print" && id != "println" && id != "eprintln" {
            return Err("unsupported entry macro".into());
        }
        let mut fmt = m.clone();
        fmt.path = syn::parse_quote!(format);
        let text = if fmt.tokens.is_empty() {
            "\"\"".to_owned()
        } else {
            self.expr(&Expr::Macro(syn::ExprMacro {
                attrs: vec![],
                mac: fmt,
            }))?
        };
        if id == "eprintln" {
            return Ok(format!("std.sys.Stdio.eprintln({text})"));
        }
        let text = if id == "println" {
            let prefix = text.strip_suffix('"').ok_or("expected formatted output")?;
            format!("{prefix}\\n\"")
        } else {
            text
        };
        Ok(format!("std.sys.Stdio.write_out({text})?"))
    }
    pub(super) fn statements(&mut self, b: &Block) -> Result<String> {
        let mut lines = vec![];
        for (index, s) in b.stmts.iter().enumerate() {
            match s {
                Stmt::Macro(m) if m.attrs.is_empty() && m.mac.path.is_ident("assert") => {
                    let args = m
                        .mac
                        .parse_body_with(
                            syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated,
                        )
                        .map_err(|e| e.to_string())?;
                    if args.len() != 1
                        && !(args.len() == 2
                            && matches!(&args[1],Expr::Lit(l) if matches!(&l.lit,Lit::Str(s) if !s.value().contains(['{','}']))))
                    {
                        return Err("unsupported assertion message".into());
                    }
                    lines.push(format!("assert {}", self.expr(&args[0])?));
                }
                Stmt::Macro(m) if self.entry && m.attrs.is_empty() => {
                    lines.push(self.print(&m.mac)?)
                }
                Stmt::Expr(Expr::Macro(m), _) if self.entry && m.attrs.is_empty() => {
                    lines.push(self.print(&m.mac)?)
                }
                Stmt::Item(Item::Fn(f)) if self.functions.contains(&f.sig.ident.to_string()) => {}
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
                    if let Some(line) = self.return_default(l, &init.expr)? {
                        lines.push(line);
                        continue;
                    }
                    if init.diverge.is_none()
                        && let Pat::Tuple(p) = &l.pat
                        && let Expr::Try(t) = &*init.expr
                        && self.result_return
                    {
                        let rhs = self.expr(&t.expr)?;
                        let pair = format!("rust_result_{}", self.locals.len());
                        lines.push(format!("let {pair} = match {rhs} {{ .Ok(value) => move value, .Err(error) => {{ return .Err(move error) }} }}"));
                        for (i, pat) in p.elems.iter().enumerate() {
                            let slot = self.bind(pat)?;
                            lines.push(format!("let {slot} = {pair}.{i}"));
                        }
                        continue;
                    }
                    if let Pat::Ident(id) = &l.pat
                        && init.diverge.is_none()
                        && let Expr::Call(c) = &*init.expr
                        && c.args.is_empty()
                        && matches!(&*c.func,Expr::Path(p) if p.path.segments.len()==2&&p.path.segments[0].ident=="Vec"&&p.path.segments[1].ident=="new")
                        && let Some(t) = self
                            .returned_local
                            .as_ref()
                            .filter(|(key, _)| id.ident == key)
                            .map(|(_, t)| t.clone())
                            .or_else(|| {
                                self.field_types
                                    .get(&(self.owner.clone()?, id.ident.to_string()))
                                    .cloned()
                            })
                        && t.starts_with("Vec<")
                    {
                        let pin = self.bind(&l.pat)?;
                        self.local_types.insert(id.ident.to_string(), t.clone());
                        lines.push(format!("let {pin}: {t} = []"));
                        continue;
                    }
                    if let Pat::Ident(id) = &l.pat
                        && init.diverge.is_none()
                        && id.mutability.is_none()
                        && id.by_ref.is_none()
                        && id.subpat.is_none()
                        && self
                            .local_types
                            .get(&id.ident.to_string())
                            .is_some_and(|t| t == "str")
                        && let Expr::MethodCall(c) = &*init.expr
                        && c.method == "to_string"
                        && c.args.is_empty()
                        && c.turbofish.is_none()
                        && let Expr::MethodCall(r) = &*c.receiver
                        && r.method == "as_ref"
                        && r.args.is_empty()
                        && r.turbofish.is_none()
                        && matches!(&*r.receiver,Expr::Path(p) if p.path.is_ident(&id.ident))
                    {
                        continue;
                    }
                    if let Pat::Type(typed) = &l.pat {
                        let Pat::Ident(id) = &*typed.pat else {
                            return Err("typed pattern".into());
                        };
                        let ty = module_type(&typed.ty, &self.types, self.owner.as_deref())
                            .or_else(|error| {
                                if self.generic_records.is_empty() {
                                    return Err(error);
                                }
                                crate::generic::resolve(
                                    &typed.ty,
                                    &self.types,
                                    &[],
                                    &self.generic_records,
                                )
                            })?;
                        let rhs = if let Expr::Call(c) = &*init.expr
                            && let Expr::Path(path) = &*c.func
                            && path.path.segments.len() == 2
                            && path.path.segments[0].ident == "Vec"
                            && ty.starts_with("Vec<")
                        {
                            let elem = &ty[4..ty.len() - 1];
                            match (
                                path.path.segments[1].ident.to_string().as_str(),
                                c.args.len(),
                            ) {
                                ("new", 0) => format!("Vec.new<{elem}>()"),
                                ("with_capacity", 1) => {
                                    format!("Vec.with_capacity<{elem}>({})", self.arg(&c.args[0])?)
                                }
                                _ => return Err("vector constructor".into()),
                            }
                        } else if ty == "Vec<u32>"
                            && let Some(rhs) = self.flat_chars(&init.expr, false)?
                        {
                            rhs
                        } else {
                            self.expr(&init.expr)?
                        };
                        let target = self.bind(&typed.pat)?;
                        self.local_types.insert(id.ident.to_string(), ty.clone());
                        lines.push(format!("let {target}: {ty} = {rhs}"));
                        continue;
                    }
                    if let Pat::Ident(id) = &l.pat
                        && let Expr::Try(t) = &*init.expr
                        && init.diverge.is_none()
                    {
                        let rhs = self.expr(&t.expr)?;
                        let key = id.ident.to_string();
                        if let Expr::Call(c) = &*t.expr
                            && let Expr::Path(p) = &*c.func
                            && let Some(fun) = p.path.get_ident()
                            && let Some(ty) = self.ok_types.get(&fun.to_string())
                        {
                            self.local_types.insert(key.clone(), ty.clone());
                        }
                        let v = if self.locals.contains(&key) {
                            let v = format!("unwrapped_{key}");
                            if self.renamed.insert(key, v.clone()).is_some() {
                                return Err("duplicate shadow".into());
                            }
                            v
                        } else {
                            self.bind(&l.pat)?
                        };
                        if self.result_return {
                            lines.push(format!("let {v} = match {rhs} {{ .Ok(value) => value, .Err(error) => {{ return .Err(error) }} }}"));
                        } else {
                            lines.push(format!("let .Some({v}) = {rhs} else {{ return .None }}"));
                        }
                        continue;
                    }
                    if let Pat::Ident(id) = &l.pat
                        && let Expr::MethodCall(m) = &*init.expr
                        && m.method == "unwrap_or"
                        && m.args.len() == 1
                        && let Expr::Path(path) = &*m.receiver
                        && path.path.is_ident(&id.ident)
                        && self.locals.contains(&id.ident.to_string())
                    {
                        let rhs = self.arg(&m.args[0])?;
                        let v = format!("defaulted_{}", id.ident);
                        self.renamed.insert(id.ident.to_string(), v.clone());
                        lines.push(format!(
                            "let {v} = if v_{} is .Some(value) {{ value }} else {{ {rhs} }}",
                            id.ident
                        ));
                        continue;
                    }
                    if let Pat::Ident(id) = &l.pat
                        && let Expr::Reference(r) = &*init.expr
                        && let Expr::Index(i) = &*r.expr
                        && !matches!(&*i.index, Expr::Range(_))
                        && let Some(inner) = self
                            .infer(&i.expr)
                            .and_then(|t| t.strip_prefix("Vec<")?.strip_suffix('>'))
                            .map(str::to_owned)
                    {
                        let record = self
                            .generic_records
                            .contains_key(inner.split('<').next().unwrap());
                        self.local_types.insert(id.ident.to_string(), inner);
                        if record
                            && self.in_loop
                            && r.mutability.is_none()
                            && init.diverge.is_none()
                        {
                            // A borrowed vector element may escape through a copied Rust field.
                            // Obtain an owned record. Invalid indices still trap in release builds.
                            let vec = self.arg(&i.expr)?;
                            let key = self.expr(&i.index)?;
                            let var = self.bind(&l.pat)?;
                            self.indexed_records.insert(id.ident.to_string());
                            lines.push(format!("let .Some({var}) = {vec}.get_cloned({key}) else {{ assert false; break }}"));
                            continue;
                        }
                    }
                    let rhs = if let Expr::Reference(r) = &*init.expr
                        && r.mutability.is_none()
                        && let Expr::Index(i) = &*r.expr
                        && matches!(&*i.index, Expr::Range(_))
                        && self.infer(&i.expr) == Some("str")
                        && let Pat::Ident(id) = &l.pat
                        && id.mutability.is_none()
                    {
                        let view = self.arg(&r.expr)?;
                        self.borrowed_strings.insert(id.ident.to_string());
                        self.local_types.insert(id.ident.to_string(), "str".into());
                        view
                    } else {
                        self.expr(&init.expr)?
                    };
                    let otherwise = if let Some((_, other)) = &init.diverge {
                        format!(" else {}", self.expr(other)?)
                    } else {
                        String::new()
                    };
                    if let Pat::Ident(id) = &l.pat
                        && self.borrowed_strings.contains(&id.ident.to_string())
                        && !self.renamed.contains_key(&id.ident.to_string())
                        && id.by_ref.is_none()
                        && id.subpat.is_none()
                        && id.mutability.is_none()
                        && init.diverge.is_none()
                        && let Expr::MethodCall(m) = &*init.expr
                        && matches!(m.method.to_string().as_str(), "trim" | "trim_end")
                        && matches!(&*m.receiver,Expr::Path(p) if p.path.is_ident(&id.ident))
                    {
                        let target = format!("trimmed_{}", id.ident);
                        self.renamed.insert(id.ident.to_string(), target.clone());
                        lines.push(format!("let {target} = {rhs}"));
                        continue;
                    }
                    if let Pat::Ident(id) = &l.pat
                        && self.locals.contains(&id.ident.to_string())
                        && id.by_ref.is_none()
                        && id.subpat.is_none()
                        && init.diverge.is_none()
                        && let Expr::MethodCall(m) = &*init.expr
                        && m.method == "trim_matches"
                        && let Expr::Path(p) = &*m.receiver
                        && p.path.is_ident(&id.ident)
                        && !self.borrowed_strings.contains(&id.ident.to_string())
                    {
                        lines.push(format!("v_{} = {rhs}", id.ident));
                        continue;
                    }
                    if let Pat::Ident(id) = &l.pat
                        && let Some(ty) = self.infer(&init.expr).map(str::to_owned)
                    {
                        self.local_types.insert(id.ident.to_string(), ty);
                    }
                    self.mark_taken(&l.pat, &init.expr);
                    let pattern = self.bind(&l.pat)?;
                    lines.push(format!("let {pattern} = {rhs}{otherwise}"));
                }
                Stmt::Expr(Expr::Try(t), Some(_)) if self.result_return => {
                    let rhs = self.expr(&t.expr)?;
                    lines.push(format!(
                        "match {rhs} {{ .Ok(_) => {{}}, .Err(error) => {{ return .Err(error) }} }}"
                    ))
                }
                Stmt::Expr(Expr::If(branch), _)
                    if index > 0
                        && branch.else_branch.is_none()
                        && let Some(cond) =
                            crate::iterators::prefix_shorter(&b.stmts[index - 1], &branch.cond) =>
                {
                    let mut optimized = branch.clone();
                    *optimized.cond = cond;
                    lines.push(self.expr(&Expr::If(optimized))?);
                }
                Stmt::Expr(Expr::MethodCall(m), Some(_))
                    if m.method == "drain"
                        && m.turbofish.is_none()
                        && m.args.len() == 1
                        && let Expr::Range(r) = &m.args[0]
                        && r.start.is_none()
                        && matches!(r.limits, syn::RangeLimits::HalfOpen(_))
                        && let Some(end) = &r.end
                        && self.infer(&m.receiver) == Some("str")
                        && matches!(&*m.receiver, Expr::Field(_) | Expr::Path(_)) =>
                {
                    let source = self.arg(&m.receiver)?;
                    let end = self.expr(end)?;
                    lines.push(format!("{{ let offset: u64 = {end}; if offset > 0 {{ {source} = {source}[offset..{source}.len()].clone() }} }}"));
                }
                Stmt::Expr(Expr::MethodCall(m), Some(_))
                    if m.method == "drain"
                        && m.turbofish.is_none()
                        && m.args.len() == 1
                        && let Expr::Range(r) = &m.args[0]
                        && r.start.is_none()
                        && matches!(r.limits, syn::RangeLimits::HalfOpen(_))
                        && let Some(end) = &r.end
                        && self.infer(&m.receiver) == Some("std.bytes.Bytes")
                        && matches!(&*m.receiver, Expr::Field(_) | Expr::Path(_)) =>
                {
                    let source = self.arg(&m.receiver)?;
                    let end = self.expr(end)?;
                    lines.push(format!("{{ let rest = std.bytes.Bytes.new(); rest.push_bytes({source}.view_range({end}, {source}.len())); {source} = move rest }}"));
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
    fn flat_chars(&self, e: &Expr, string: bool) -> Result<Option<String>> {
        if let Expr::MethodCall(c) = e
            && c.method == "collect"
            && c.args.is_empty()
            && c.turbofish.is_none()
            && let Expr::MethodCall(m) = &*c.receiver
            && m.method == "flat_map"
            && m.args.len() == 1
            && let Expr::Path(map) = &m.args[0]
            && let Some(f) = &self.char_binding
            && map.path.is_ident(f)
            && let Expr::MethodCall(chars) = &*m.receiver
            && chars.method == "chars"
            && chars.args.is_empty()
        {
            let text = self.arg(&chars.receiver)?;
            let (init, push) = if string {
                ("\"\"", "std.text.push_scalar(mut output, mapped)")
            } else {
                ("Vec.new<u32>()", "output.push(mapped)")
            };
            return Ok(Some(format!(
                "{{\n    let output = {init}\n    for ch in {text}.chars() {{\n        for mapped in {f}(ch) {{ {push} }}\n    }}\n    output\n}}"
            )));
        }
        Ok(None)
    }
    pub(super) fn extended(&self, e: &Expr) -> Result<String> {
        if let Expr::MethodCall(call) = e
            && let Some(code) = self.iterator_chain(call)?
        {
            return Ok(code);
        }
        if let Some(code) = self.flat_chars(e, true)? {
            return Ok(code);
        }
        match e {
            Expr::Path(p)
                if p.path.segments.len() == 2
                    && p.path.segments[0].ident == "i32"
                    && p.path.segments[1].ident == "MAX" =>
            {
                Ok("2147483647".into())
            }
            Expr::Loop(l) if l.label.is_none() => {
                let mut child = self.clone();
                child.in_loop = true;
                Ok(format!("loop {}", child.statements(&l.body)?))
            }
            Expr::If(i)
                if i.else_branch.is_none()
                    && let Expr::Let(cond) = &*i.cond =>
            {
                self.option_branch(cond, &i.then_branch)
            }
            Expr::While(w) if w.label.is_none() => Ok(format!(
                "while {} {}",
                self.expr(&w.cond)?,
                self.clone().statements(&w.body)?
            )),
            Expr::ForLoop(f)
                if f.label.is_none()
                    && let Expr::MethodCall(chain) = &*f.expr
                    && chain.method == "chain"
                    && chain.turbofish.is_none()
                    && chain.args.len() == 1
                    && let Expr::MethodCall(iter) = &*chain.receiver
                    && iter.method == "into_iter"
                    && iter.args.is_empty()
                    && iter.turbofish.is_none()
                    && matches!(&*iter.receiver,Expr::Field(field) if matches!(&*field.base,Expr::MethodCall(_)))
                    && matches!(&chain.args[0],Expr::Field(field) if matches!(&*field.base,Expr::MethodCall(_))) =>
            {
                // Evaluate both calls once, in source order, before visiting either vector.
                let left = self.expr(&iter.receiver)?;
                let right = self.expr(&chain.args[0])?;
                let mut child = self.clone();
                let v = child.bind(&f.pat)?;
                child.consumed_items.insert(name(&f.pat)?);
                let body = child.statements(&f.body)?;
                Ok(format!(
                    "{{ let first_run = {left}; let second_run = {right}; first_run.append_move(move second_run); for {v} in move first_run {body} }}"
                ))
            }
            Expr::ForLoop(f)
                if f.label.is_none()
                    && let Expr::Path(path) = &*f.expr
                    && let Some(var) = path.path.get_ident()
                    && self.moved_params.contains(&var.to_string())
                    && let Some(inner) = self
                        .infer(&f.expr)
                        .and_then(|ty| ty.strip_prefix("Vec<")?.strip_suffix('>')) =>
            {
                let mut child = self.clone();
                let v = child.bind(&f.pat)?;
                child.local_types.insert(name(&f.pat)?, inner.into());
                child.consumed_items.insert(name(&f.pat)?);
                Ok(format!(
                    "for {v} in move {} {}",
                    self.arg(&f.expr)?,
                    child.statements(&f.body)?
                ))
            }
            Expr::ForLoop(f)
                if f.label.is_none()
                    && let Expr::Reference(r) = &*f.expr
                    && r.mutability.is_none()
                    && self
                        .infer(&r.expr)
                        .is_some_and(|t| t.starts_with("Vec<") || t == "Map<str, bool>") =>
            {
                let mut child = self.clone();
                let mut seq = self.arg(&r.expr)?;
                let v = child.bind(&f.pat)?;
                if self.infer(&r.expr) == Some("Map<str, bool>") {
                    seq = format!("rust_sorted_keys({seq}.keys())");
                    child.local_types.insert(name(&f.pat)?, "str".into());
                }
                Ok(format!("for {v} in {seq} {}", child.statements(&f.body)?))
            }
            Expr::ForLoop(f)
                if f.label.is_none()
                    && let Expr::MethodCall(m) = &*f.expr
                    && m.method == "keys"
                    && m.args.is_empty()
                    && self.infer(&m.receiver) == Some("Map<str, str>") =>
            {
                let mut child = self.clone();
                let v = child.bind(&f.pat)?;
                child.local_types.insert(name(&f.pat)?, "str".into());
                Ok(format!(
                    "for {v} in rust_sorted_keys({}.keys()) {}",
                    self.arg(&m.receiver)?,
                    child.statements(&f.body)?
                ))
            }
            Expr::ForLoop(f)
                if matches!(&*f.pat, Pat::Tuple(_))
                    && self.infer(&f.expr) == Some("Vec<(str, str)>") =>
            {
                self.pair_loop(f)
            }
            Expr::ForLoop(f)
                if f.label.is_none()
                    && let Expr::MethodCall(m) = &*f.expr
                    && m.method == "enumerate"
                    && m.args.is_empty()
                    && let Expr::MethodCall(it) = &*m.receiver
                    && it.method == "chars"
                    && it.args.is_empty()
                    && let Pat::Tuple(t) = &*f.pat
                    && t.elems.len() == 2 =>
            {
                let mut scope = self.clone();
                let idx = scope.bind(&t.elems[0])?;
                let ch = scope.bind_scalar(&t.elems[1])?;
                let body = scope.statements(&f.body)?;
                let text = self.arg(&it.receiver)?;
                Ok(format!(
                    "let counter_{idx}: u64 = 0\nfor {ch} in {text}.chars() {{\n    let {idx} = counter_{idx}\n    counter_{idx} += 1\n{}",
                    &body[2..]
                ))
            }
            Expr::ForLoop(f)
                if f.label.is_none()
                    && let Expr::MethodCall(m) = &*f.expr
                    && m.method == "iter"
                    && m.args.is_empty()
                    && let Pat::Reference(r) = &*f.pat
                    && r.mutability.is_none() =>
            {
                let mut scope = self.clone();
                let v = scope.bind(&r.pat)?;
                Ok(format!(
                    "for {v} in {} {}",
                    self.arg(&m.receiver)?,
                    scope.statements(&f.body)?
                ))
            }
            Expr::ForLoop(f) if f.label.is_none() && matches!(&*f.expr, Expr::Call(_)) => {
                let mut scope = self.clone();
                let v = scope.bind(&f.pat)?;
                Ok(format!(
                    "for {v} in {} {}",
                    self.arg(&f.expr)?,
                    scope.statements(&f.body)?
                ))
            }
            Expr::Macro(m) if m.mac.path.is_ident("vec") && m.attrs.is_empty() => {
                let elements = m
                    .mac
                    .parse_body_with(
                        syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated,
                    )
                    .map_err(|e| e.to_string())?;
                let values=elements.iter().map(|e| {
                    if matches!(e,Expr::Struct(s) if s.path.get_ident().is_some_and(|n|self.generic_records.contains_key(&n.to_string()))) {
                        return self.expr(e);
                    }
                    if !matches!(e,Expr::MethodCall(c) if c.args.is_empty() && matches!(c.method.to_string().as_str(),"to_string"|"to_owned") && matches!(&*c.receiver, Expr::Lit(l) if matches!(l.lit,Lit::Str(_)))) { return Err("expected owned string literal vector".into()) }
                    self.expr(e)
                }).collect::<Result<Vec<_>>>()?;
                Ok(format!("[{}]", values.join(", ")))
            }
            Expr::Macro(m) if m.mac.path.is_ident("matches") => {
                let args = syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated
                    .parse2(m.mac.tokens.clone())
                    .map_err(|e| e.to_string())?;
                if args.len() != 2 || !matches!(&args[0], Expr::Path(_)) {
                    return Err("unsupported matches! inputs".into());
                }
                let target = self.arg(&args[0])?;
                fn alternatives(e: &Expr, target: &str) -> Result<String> {
                    match e {
                        Expr::Binary(b) if matches!(b.op, BinOp::BitOr(_)) => Ok(format!(
                            "({} || {})",
                            alternatives(&b.left, target)?,
                            alternatives(&b.right, target)?
                        )),
                        Expr::Lit(l) if let Lit::Str(s) = &l.lit => {
                            Ok(format!("{target} == {}", quoted(&s.value())))
                        }
                        Expr::Lit(l) if let Lit::Char(c) = &l.lit => {
                            Ok(format!("{target} == {}", c.value() as u32))
                        }
                        Expr::Lit(l) if let Lit::Byte(c) = &l.lit => {
                            Ok(format!("{target} == {}", c.value()))
                        }
                        _ => Err("expected string or char alternatives".into()),
                    }
                }
                alternatives(&args[1], &target)
            }
            Expr::Macro(m) if m.mac.path.is_ident("concat") => {
                let parts =
                    syn::punctuated::Punctuated::<syn::LitStr, syn::Token![,]>::parse_terminated
                        .parse2(m.mac.tokens.clone())
                        .map_err(|e| e.to_string())?;
                Ok(quoted(
                    &parts.iter().map(syn::LitStr::value).collect::<String>(),
                ))
            }
            Expr::Match(m) if let Some(value) = self.utf8_match(m)? => Ok(value),
            Expr::Match(m) if matches!(&*m.expr, Expr::Path(_)) => {
                let mut subject = self.arg(&m.expr)?;
                let consuming = matches!(&*m.expr,Expr::Path(p) if p.path.get_ident().is_some_and(|id|self.consumed_items.contains(&id.to_string())));
                if consuming {
                    subject = format!("move {subject}");
                }
                let mut arms = Vec::new();
                let mut fallback = false;
                let mut seen = BTreeSet::new();
                let mut domain = None;
                for arm in &m.arms {
                    if arm.guard.is_some() || fallback {
                        return Err("guard or unreachable branch".into());
                    }

                    let pats = match &arm.pat {
                        Pat::Or(or) => or.cases.iter().collect(),
                        pat => vec![pat],
                    };
                    for pat in pats {
                        let mut branch = self.clone();
                        let key = match pat {
                            Pat::Struct(_) | Pat::TupleStruct(_) => {
                                let (name, v, key) =
                                    branch.payload_pattern(pat, self.infer(&m.expr))?;
                                if consuming && let Pat::TupleStruct(t) = pat {
                                    for field in &t.elems {
                                        if let Pat::Ident(id) = field {
                                            branch.borrowed_strings.remove(&id.ident.to_string());
                                            branch.consumed_items.insert(id.ident.to_string());
                                        }
                                    }
                                }
                                if domain
                                    .replace(name.clone())
                                    .is_some_and(|prev| prev != name)
                                    || !seen.insert(v)
                                {
                                    return Err("mixed or duplicate enum pattern".into());
                                }
                                key
                            }
                            Pat::Path(p) if p.qself.is_none() => {
                                let (name, v) = self.variant(&p.path)?;
                                if domain
                                    .replace(name.clone())
                                    .is_some_and(|prev| prev != name)
                                    || !seen.insert(v.clone())
                                {
                                    return Err("mixed or duplicate enum pattern".into());
                                }
                                format!(".V{v}")
                            }
                            Pat::Lit(l) if let Lit::Str(s) = &l.lit => quoted(&s.value()),
                            Pat::Wild(_) => {
                                fallback = true;
                                "_".into()
                            }
                            _ => return Err("unsupported match key".into()),
                        };
                        let mut result = branch.expr(&arm.body)?;
                        if consuming && result.contains('\n') {
                            result = if result.trim() == "{\n\n}" {
                                "{}".into()
                            } else {
                                result.replace('\n', "\n    ")
                            };
                        }
                        arms.push(format!("    {key} => {result},"));
                    }
                }
                if !fallback && !domain.is_some_and(|name| self.variants[&name] == seen) {
                    return Err("nonexhaustive match".into());
                }
                Ok(format!("match {subject} {{\n{}\n}}", arms.join("\n")))
            }
            Expr::Lit(s) if let Lit::Str(v) = &s.lit => Ok(quoted(&v.value())),
            Expr::Path(p) if p.path.is_ident("None") => Ok(".None".into()),
            Expr::Path(p) if p.qself.is_none() && p.path.segments.len() == 2 => {
                let (name, v) = self.variant(&p.path)?;
                if self.payloads.contains_key(&(name.clone(), v.clone())) {
                    return Err("expected payload constructor".into());
                }
                Ok(format!("{name}.V{v}"))
            }
            // Blood returns owned values. Materialize a borrowed field at a
            // value boundary. arg() elides this copy for a read-only caller.
            Expr::Reference(r)
                if r.mutability.is_none()
                    && matches!(&*r.expr, Expr::Field(_))
                    && self
                        .infer(&r.expr)
                        .is_some_and(|t| t == "str" || t.starts_with("Vec<")) =>
            {
                Ok(format!("{}.clone()", self.arg(&r.expr)?))
            }
            Expr::Reference(r) if r.mutability.is_none() => self.expr(&r.expr),
            Expr::Reference(r)
                if matches!(&*r.expr, Expr::Path(_))
                    && self.infer(&r.expr).is_some_and(|t| t.starts_with("Vec<")) =>
            {
                Ok(format!("mut {}", self.arg(&r.expr)?))
            }
            Expr::Return(r) if r.expr.is_none() => Ok("return".into()),
            Expr::Unary(u) if matches!(u.op, syn::UnOp::Not(_)) => {
                Ok(format!("!{}", self.expr(&u.expr)?))
            }
            Expr::Field(f) if let Member::Named(n) = &f.member => {
                let prefix = if self.consumes_self
                    && matches!(&*f.base,Expr::Path(p) if p.path.is_ident("self"))
                    && self.infer(e).is_some_and(|t| self.types.contains(t))
                {
                    "move "
                } else {
                    ""
                };
                Ok(format!("{prefix}{}.{}", self.arg(&f.base)?, n))
            }
            Expr::Return(r) => Ok(format!(
                "return {}",
                self.expr(r.expr.as_ref().ok_or("empty return")?)?
            )),
            Expr::ForLoop(f)
                if f.label.is_none()
                    && let Expr::MethodCall(m) = &*f.expr
                    && m.method == "chars"
                    && m.args.is_empty() =>
            {
                let mut child = self.clone();
                let c = child.bind_scalar(&f.pat)?;
                Ok(format!(
                    "for {c} in {}.chars() {}",
                    self.arg(&m.receiver)?,
                    child.statements(&f.body)?
                ))
            }
            Expr::Break(b) if b.label.is_none() && b.expr.is_none() => Ok("break".into()),
            Expr::ForLoop(f)
                if f.label.is_none()
                    && let Expr::MethodCall(rev) = &*f.expr
                    && rev.method == "rev"
                    && rev.args.is_empty()
                    && rev.turbofish.is_none()
                    && let Expr::Paren(group) = &*rev.receiver
                    && let Expr::Range(range) = &*group.expr
                    && matches!(range.limits, syn::RangeLimits::Closed(_)) =>
            {
                let lo = range.start.as_ref().ok_or("missing range start")?;
                let hi = range.end.as_ref().ok_or("missing range end")?;
                for bound in [lo, hi] {
                    if self.infer(bound) != Some("u64")
                        && !matches!(&**bound,Expr::Lit(l) if matches!(&l.lit,Lit::Int(n) if matches!(n.suffix(),""|"u64"|"usize")))
                    {
                        return Err("expected unsigned reverse range".into());
                    }
                }
                let mut child = self.clone();
                let idx = child.bind(&f.pat)?;
                child.local_types.insert(name(&f.pat)?, "u64".into());
                let body = child.statements(&f.body)?;
                // Advance before the body so continue cannot repeat an index.
                // Keep a separate flag for the inclusive zero lower bound.
                Ok(format!(
                    "{{\n    let reverse_low: u64 = {}\n    let reverse_at: u64 = {}\n    let reverse_more = reverse_at >= reverse_low\n    while reverse_more {{\n        let {idx} = reverse_at\n        reverse_more = reverse_at > reverse_low\n        if reverse_more {{ reverse_at -= 1 }}\n{}\n}}",
                    self.arg(lo)?,
                    self.arg(hi)?,
                    body[2..]
                        .lines()
                        .map(|s| format!("    {s}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                ))
            }
            Expr::ForLoop(f)
                if f.label.is_none()
                    && let Expr::Range(r) = &*f.expr
                    && matches!(r.limits, syn::RangeLimits::Closed(_)) =>
            {
                let lo = self.arg(r.start.as_ref().ok_or("missing range start")?)?;
                let hi = self.arg(r.end.as_ref().ok_or("missing range end")?)?;
                let mut child = self.clone();
                let index = child.bind(&f.pat)?;
                let body = child.statements(&f.body)?;
                Ok(format!("for {index} in {lo}..={hi} {body}"))
            }
            Expr::ForLoop(f)
                if f.label.is_none()
                    && let Expr::MethodCall(m) = &*f.expr
                    && m.method == "enumerate"
                    && m.args.is_empty()
                    && let Expr::MethodCall(it) = &*m.receiver
                    && it.method == "iter"
                    && it.args.is_empty()
                    && let Pat::Tuple(t) = &*f.pat
                    && t.elems.len() == 2 =>
            {
                let mut child = self.clone();
                let idx = child.bind(&t.elems[0])?;
                let item = child.bind(&t.elems[1])?;
                let values = self.arg(&it.receiver)?;
                let body = child.statements(&f.body)?;
                Ok(format!(
                    "for {idx} in 0..{values}.len() {{\n    let {item} = {values}[{idx}].clone()\n{}",
                    &body[2..]
                ))
            }
            Expr::Binary(b)
                if let Expr::Index(i) = &*b.left
                    && let Expr::Range(r) = &*i.index
                    && matches!(r.limits, syn::RangeLimits::HalfOpen(_))
                    && let Expr::Unary(u) = &*b.right
                    && matches!(u.op, syn::UnOp::Deref(_)) =>
            {
                Ok(format!(
                    "rust_equal_window({}, {}, {}, {})",
                    self.arg(&i.expr)?,
                    self.arg(r.start.as_ref().ok_or("window start")?)?,
                    self.arg(r.end.as_ref().ok_or("window end")?)?,
                    self.arg(&u.expr)?
                ))
            }
            Expr::Index(i) if !matches!(&*i.index, Expr::Range(_)) => {
                Ok(format!("{}[{}]", self.arg(&i.expr)?, self.arg(&i.index)?))
            }
            Expr::Continue(c) if c.label.is_none() => Ok("continue".into()),
            Expr::Assign(a)
                if matches!(&*a.left, Expr::Path(_))
                    || matches!(&*a.left,Expr::Field(f) if matches!(&*f.base,Expr::Path(p) if p.path.is_ident("self") || p.path.get_ident().is_some_and(|id|self.locals.contains(&id.to_string())))) =>
            {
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
            Expr::Struct(s) if s.qself.is_none() && s.rest.is_some() => {
                let name = if s.path.is_ident("Self") {
                    self.owner.as_deref().ok_or("Self outside impl")?.to_owned()
                } else {
                    s.path
                        .get_ident()
                        .ok_or("unsupported update owner")?
                        .to_string()
                };
                let Some(Expr::Call(call)) = s.rest.as_deref() else {
                    return Err("expected default update".into());
                };
                let Expr::Path(path) = &*call.func else {
                    return Err("expected default constructor".into());
                };
                let parts = &path.path.segments;
                if !self.defaults.contains(&name)
                    || !call.args.is_empty()
                    || path.qself.is_some()
                    || path.path.leading_colon.is_some()
                    || parts.len() != 2
                    || parts[1].ident != "default"
                    || parts.iter().any(|p| !p.arguments.is_empty())
                    || !(parts[0].ident == name
                        || (parts[0].ident == "Self" && self.owner.as_ref() == Some(&name)))
                {
                    return Err("unsupported default update".into());
                }
                // Rust evaluates all explicit fields before the base expression.
                let mut lines = vec![];
                let mut fields = vec![];
                for field in &s.fields {
                    let Member::Named(key) = &field.member else {
                        return Err("unnamed update field".into());
                    };
                    if !self
                        .field_types
                        .contains_key(&(name.clone(), key.to_string()))
                        || fields.contains(key)
                    {
                        return Err(format!("invalid update field {key}"));
                    }
                    lines.push(format!("let update_{key} = {}", self.expr(&field.expr)?));
                    fields.push(key.clone());
                }
                lines.push(format!("let rust_base = {name}.default()"));
                for key in fields {
                    lines.push(format!("rust_base.{key} = move update_{key}"));
                }
                lines.push("move rust_base".into());
                Ok(format!("{{\n    {}\n}}", lines.join("\n    ")))
            }
            Expr::Struct(s)
                if s.rest.is_none() && s.qself.is_none() && s.path.segments.len() == 2 =>
            {
                let (ty, v) = self.variant(&s.path)?;
                let expected = self
                    .payloads
                    .get(&(ty.clone(), v.clone()))
                    .ok_or("expected record variant")?;
                let mut seen = BTreeSet::new();
                let mut fields = Vec::new();
                for f in &s.fields {
                    let Member::Named(n) = &f.member else {
                        return Err("unnamed enum field".into());
                    };
                    if !seen.insert(n.to_string())
                        || !expected.iter().any(|(key, _)| key == &n.to_string())
                    {
                        return Err("invalid payload field".into());
                    }
                    fields.push(format!("f_{n}: {}", self.expr(&f.expr)?));
                }
                if seen.len() != expected.len() {
                    return Err("missing payload field".into());
                }
                Ok(format!("{ty}.V{v} {{ {} }}", fields.join(", ")))
            }
            Expr::Struct(s)
                if s.rest.is_none()
                    && s.path.get_ident().is_some_and(|n| {
                        self.types.contains(&n.to_string()) || n == "Self" && self.owner.is_some()
                    }) =>
            {
                let mut fields = vec![];
                for f in &s.fields {
                    let Member::Named(n) = &f.member else {
                        return Err("unnamed field".into());
                    };
                    let mut value = self.expr(&f.expr)?;
                    if value == "[]"
                        && s.path.is_ident("Self")
                        && let Some(owner) = &self.owner
                        && self
                            .field_types
                            .get(&(owner.split('<').next().unwrap().to_string(), n.to_string()))
                            .is_some_and(|t| t == "std.bytes.Bytes")
                    {
                        value = "std.bytes.Bytes.new()".into();
                    }
                    if let Expr::Field(field) = &f.expr
                        && let Expr::Path(path) = &*field.base
                        && let Some(base) = path.path.get_ident()
                    {
                        if self.taken_records.contains(&base.to_string()) {
                            value = format!("move {value}");
                        } else if self.indexed_records.contains(&base.to_string())
                            && self.infer(&f.expr) == Some("str")
                        {
                            value.push_str(".clone()");
                        }
                    }
                    if matches!(&f.expr,Expr::Path(p) if p.path.get_ident().is_some_and(|k|self.moved_params.contains(&k.to_string())))
                    {
                        value = format!("move {value}");
                    } else if matches!(&f.expr, Expr::Path(p) if p.path.get_ident().is_some_and(|k|self.read_params.contains(&k.to_string())))
                        && self
                            .infer(&f.expr)
                            .is_some_and(|ty| ty.starts_with("Vec<") || ty == "Option<str>")
                    {
                        value.push_str(".clone()");
                    }
                    fields.push(format!("{n}: {value}"))
                }
                Ok(format!(
                    "{} {{ {} }}",
                    if s.path.is_ident("Self") {
                        self.owner
                            .as_deref()
                            .ok_or("Self outside impl")?
                            .split('<')
                            .next()
                            .unwrap()
                            .to_owned()
                    } else {
                        s.path.get_ident().unwrap().to_string()
                    },
                    fields.join(", ")
                ))
            }
            Expr::Call(c)
                if let Some(place) = Self::take_place(c)
                    && self.infer(place) == Some("str") =>
            {
                Ok(format!("std.mem.take(mut {})", self.arg(place)?))
            }
            Expr::Call(c) if let Expr::Path(p) = &*c.func => {
                let id = p
                    .path
                    .segments
                    .iter()
                    .map(|s| s.ident.to_string())
                    .collect::<Vec<_>>()
                    .join("::");
                if let Some(output) = &self.associated_output
                    && c.args.is_empty()
                    && p.qself.is_none()
                    && p.path.segments.len() == 2
                    && p.path.segments[1].ident == "default"
                    && p.path.segments.iter().all(|s| s.arguments.is_none())
                {
                    let base = p.path.segments[0].ident.to_string();
                    if self.defaults.contains(&base) && self.generic_records.get(&base) == Some(&1)
                    {
                        return Ok(format!("{base}.default<{output}>()"));
                    }
                }
                if p.qself.is_none()
                    && let Ok((ty, v)) = self.variant(&p.path)
                {
                    let expected = self
                        .payloads
                        .get(&(ty.clone(), v.clone()))
                        .ok_or("expected tuple variant")?;
                    if expected.len() != c.args.len() || expected[0].0 != "0" {
                        return Err("invalid tuple payload".into());
                    }
                    let args = c
                        .args
                        .iter()
                        .map(|x| {
                            let value=self.expr(x)?;
                            if matches!(x,Expr::Path(p) if p.path.get_ident().is_some_and(|id|self.consumed_items.contains(&id.to_string()))) {Ok(format!("move {value}"))} else {Ok(value)}
                        })
                        .collect::<Result<Vec<_>>>()?;
                    return Ok(format!("{ty}.V{v}({})", args.join(", ")));
                }
                if p.qself.is_none()
                    && p.path.leading_colon.is_none()
                    && p.path.segments.len() == 2
                    && p.path.segments.iter().all(|s| s.arguments.is_empty())
                    && let Some((name, method)) = id.split_once("::")
                    && let Some(receiver) = (if name == "Self" {
                        self.owner.as_deref().and_then(|s| s.split('<').next())
                    } else {
                        Some(name)
                    })
                    && let Some(sig) = self.associated.get(&(receiver.into(), method.into()))
                {
                    if c.args.len() != sig.arity {
                        return Err(format!("wrong arity for {id}"));
                    }
                    let args = c
                        .args
                        .iter()
                        .enumerate()
                        .map(|(i, arg)| {
                            if sig.mutable.contains(&i) {
                                let Expr::Reference(r) = arg else {
                                    return Err("expected explicit mutable argument".into());
                                };
                                if r.mutability.is_none()
                                    || !matches!(&*r.expr, Expr::Path(_) | Expr::Field(_))
                                {
                                    return Err("expected mutable place".into());
                                }
                                Ok(format!("mut {}", self.arg(&r.expr)?))
                            } else if sig.owned_vectors.contains(&i) {
                                let value = self.expr(arg)?;
                                if matches!(arg, Expr::Path(_) | Expr::Field(_)) {
                                    Ok(format!("move {value}"))
                                } else {
                                    Ok(value)
                                }
                            } else {
                                self.arg(arg)
                            }
                        })
                        .collect::<Result<Vec<_>>>()?;
                    return Ok(format!("{receiver}.{method}({})", args.join(", ")));
                }
                if let Some(name) = id.strip_prefix("Self::")
                    && self.methods.contains(name)
                    && p.qself.is_none()
                    && p.path.segments.iter().all(|s| s.arguments.is_empty())
                {
                    let owner = self.owner.as_deref().ok_or("Self outside impl")?;
                    let args = c
                        .args
                        .iter()
                        .map(|x| self.arg(x))
                        .collect::<Result<Vec<_>>>()?;
                    let suffix = if self.effects.provider.contains(&format!(".{name}")) {
                        "?"
                    } else {
                        ""
                    };
                    return Ok(format!("{owner}.{name}({}){suffix}", args.join(", ")));
                }
                if let Some((symbol, arity)) = self.imports.get(&id) {
                    if p.qself.is_some()
                        || p.path.leading_colon.is_some()
                        || p.path.segments.iter().any(|s| !s.arguments.is_empty())
                        || c.args.len() != *arity
                        || self.locals.contains(&id)
                        || self.functions.contains(&id)
                    {
                        return Err(format!("invalid imported call {id}"));
                    }
                    let args = c
                        .args
                        .iter()
                        .map(|arg| self.expr(arg))
                        .collect::<Result<Vec<_>>>()?;
                    let suffix = if self.effects.provider.contains(&id) {
                        "?"
                    } else {
                        ""
                    };
                    return Ok(format!("{symbol}({}){suffix}", args.join(", ")));
                }
                let fun = match id.as_str() {
                    "Ok" | "Err" if c.args.len() == 1 => {
                        return Ok(format!(".{id}({})", self.expr(&c.args[0])?));
                    }
                    "Some" if c.args.len() == 1 => {
                        return Ok(format!(".Some({})", self.expr(&c.args[0])?));
                    }
                    "Command::new"
                        if self.types.contains("std::process::Command")
                            && c.args.len() == 1
                            && self.infer(&c.args[0]) == Some("[u8]") =>
                    {
                        "rust_command"
                    }
                    "BTreeSet::new" if c.args.is_empty() => {
                        return Ok("Map.new<str, bool>()".into());
                    }
                    "BTreeMap::new" if c.args.is_empty() => return Ok("Map.new<str, str>()".into()),
                    "String::from"
                        if c.args.len() == 1
                            && p.qself.is_none()
                            && p.path.leading_colon.is_none()
                            && p.path.segments.iter().all(|part| part.arguments.is_empty())
                            && !self.types.contains("String") =>
                    {
                        let value = &c.args[0];
                        if matches!(value, Expr::Lit(l) if matches!(l.lit, Lit::Str(_))) {
                            return self.expr(value);
                        }
                        if self.infer(value) == Some("str") {
                            return Ok(format!("({}).clone()", self.expr(value)?));
                        }
                        return Err("String::from requires known text".into());
                    }
                    "String::new" if c.args.is_empty() => return Ok("\"\"".into()),
                    "Vec::new" if c.args.is_empty() => return Ok("[]".into()),
                    "String::with_capacity" if c.args.len() == 1 => "std.text.with_capacity",
                    n if self.functions.contains(n) => n,
                    _ => return Err(format!("unresolved call {id}")),
                };
                let suffix = if self.effects.provider.contains(&id) {
                    "?"
                } else {
                    ""
                };
                Ok(format!(
                    "{fun}({}){suffix}",
                    c.args
                        .iter()
                        .map(|x| {
                            if matches!(x,Expr::Reference(r) if matches!(&*r.expr,Expr::Index(_)))
                                && c.args.iter().any(
                                    |a| matches!(a,Expr::Reference(r) if r.mutability.is_some()),
                                )
                            {
                                Ok(format!("{}.clone()", self.arg(x)?))
                            } else {
                                self.call_arg(x)
                            }
                        })
                        .collect::<Result<Vec<_>>>()?
                        .join(", ")
                ))
            }
            Expr::MethodCall(m)
                if m.method == "collect"
                    && m.args.is_empty()
                    && let Some(genargs) = &m.turbofish
                    && genargs.args.len() == 1
                    && matches!(&genargs.args[0],GenericArgument::Type(Type::Path(p)) if p.path.is_ident("String")) =>
            {
                let Expr::MethodCall(map) = &*m.receiver else {
                    return Err("expected map".into());
                };
                let Expr::MethodCall(chars) = &*map.receiver else {
                    return Err("expected chars".into());
                };
                if chars.method != "chars"
                    || !chars.args.is_empty()
                    || map.method != "map"
                    || map.args.len() != 1
                {
                    return Err("unsupported collect".into());
                }
                let Expr::Closure(cl) = &map.args[0] else {
                    return Err("expected mapping closure".into());
                };
                let Expr::Match(mat) = &*cl.body else {
                    return Err("expected char match".into());
                };
                if cl.inputs.len() != 1
                    || !matches!((&cl.inputs[0],&*mat.expr),(Pat::Ident(i),Expr::Path(p)) if p.path.is_ident(&i.ident))
                {
                    return Err("mapping binding".into());
                }
                let input = self.arg(&chars.receiver)?;
                let mut code =
                    format!("{{\n    let mapped = \"\"\n    for scalar in {input}.chars() {{\n");
                let mut fallback = false;
                for arm in &mat.arms {
                    if fallback || arm.guard.is_some() {
                        return Err("match guard or unreachable arm".into());
                    }
                    if let Pat::Ident(i) = &arm.pat
                        && let Expr::Path(p) = &*arm.body
                        && p.path.is_ident(&i.ident)
                    {
                        fallback = true;
                        code.push_str("        std.text.push_scalar(mut mapped, scalar)\n");
                        continue;
                    }
                    let Expr::Lit(l) = &*arm.body else {
                        return Err("mapped value".into());
                    };
                    let Lit::Char(output) = &l.lit else {
                        return Err("mapped character".into());
                    };
                    let choices = match &arm.pat {
                        Pat::Or(a) => a.cases.iter().collect::<Vec<_>>(),
                        pat => vec![pat],
                    };
                    let tests = choices
                        .iter()
                        .map(|pat| match pat {
                            Pat::Lit(l) if let Lit::Char(c) = &l.lit => {
                                Ok(format!("scalar == {}", c.value() as u32))
                            }
                            _ => Err("character pattern".to_string()),
                        })
                        .collect::<Result<Vec<_>>>()?;
                    code.push_str(&format!(
                        "        if {} {{ std.text.push_scalar(mut mapped, {}); continue }}\n",
                        tests.join(" || "),
                        output.value() as u32
                    ));
                }
                if !fallback {
                    return Err("missing fallback".into());
                }
                code.push_str("    }\n    mapped\n}");
                Ok(code)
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
                // Immediate string predicates can borrow the trimmed range.
                let a = if matches!(
                    (n.as_str(), m.args.len()),
                    ("is_empty" | "len", 0) | ("starts_with" | "ends_with" | "contains", 1)
                ) && let Expr::MethodCall(trim) = &*m.receiver
                    && trim.method == "trim"
                    && trim.args.is_empty()
                    && trim.turbofish.is_none()
                    && trim.attrs.is_empty()
                    && self.infer(&trim.receiver) == Some("str")
                {
                    format!("rust_trim_view({}, true, true)", self.arg(&trim.receiver)?)
                } else {
                    self.arg(&m.receiver)?
                };
                match (n.as_str(), m.args.len()) {
                    _ if self.infer(&m.receiver).is_some_and(|t| {
                        let method = (t.split('<').next().unwrap().to_owned(), n.clone());
                        self.native_receivers.contains(t)
                            || self.native_methods.contains(&method)
                            || self.trait_methods.contains(&method)
                    }) =>
                    {
                        let args = m
                            .args
                            .iter()
                            .map(|arg| self.arg(arg))
                            .collect::<Result<Vec<_>>>()?;
                        Ok(format!("{a}.{n}({})", args.join(", ")))
                    }
                    ("extend_from_slice", 1)
                        if self.infer(&m.receiver) == Some("std.bytes.Bytes") =>
                    {
                        Ok(format!("{a}.push_bytes({})", self.arg(&m.args[0])?))
                    }
                    ("truncate", 1) if self.infer(&m.receiver) == Some("std.bytes.Bytes") => {
                        Ok(format!("{a}.truncate({})", self.arg(&m.args[0])?))
                    }
                    ("clear", 0) if self.infer(&m.receiver) == Some("std.bytes.Bytes") => {
                        Ok(format!("{a}.clear()"))
                    }
                    ("valid_up_to", 0) if self.infer(&m.receiver) == Some("RustUtf8Error") => {
                        Ok(format!("{a}.offset"))
                    }
                    ("error_len", 0) if self.infer(&m.receiver) == Some("RustUtf8Error") => {
                        Ok(format!("{a}.width"))
                    }
                    ("unwrap_or", 1)
                        if matches!(&*m.receiver,Expr::MethodCall(inner) if inner.method=="error_len" && self.infer(&inner.receiver)==Some("RustUtf8Error"))
                            && matches!(&m.args[0], Expr::Lit(_)) =>
                    {
                        Ok(format!("({a} ?? {})", self.expr(&m.args[0])?))
                    }
                    ("extend", 1)
                        if matches!(&m.args[0], Expr::Field(_))
                            && matches!(&*m.receiver, Expr::Field(_)) =>
                    {
                        Ok(format!("{a}.append_move(move {})", self.arg(&m.args[0])?))
                    }
                    ("append", 1)
                        if let Expr::Reference(r) = &m.args[0]
                            && r.mutability.is_some()
                            && matches!(&*r.expr, Expr::Field(_) | Expr::Path(_)) =>
                    {
                        Ok(format!(
                            "{a}.append_move(std.mem.take(mut {}))",
                            self.arg(&r.expr)?
                        ))
                    }
                    ("contains", 1) if self.infer(&m.receiver) == Some("str") => {
                        let value = match &m.args[0] {
                            Expr::Lit(l) if let Lit::Char(c) = &l.lit => {
                                quoted(&c.value().to_string())
                            }
                            x => self.arg(x)?,
                        };
                        Ok(format!("{a}.contains({value})"))
                    }
                    ("strip_prefix" | "strip_suffix", 1)
                        if self.infer(&m.receiver) == Some("str") && m.turbofish.is_none() =>
                    {
                        let pattern = match &m.args[0] {
                            Expr::Lit(l) if let Lit::Char(c) = &l.lit => {
                                quoted(&c.value().to_string())
                            }
                            Expr::Lit(l) if matches!(l.lit, Lit::Str(_)) => self.arg(&m.args[0])?,
                            x if self.infer(x) == Some("str") => self.arg(x)?,
                            _ => return Err("unsupported strip pattern".into()),
                        };
                        Ok(format!(
                            "rust_strip_affix({a}, {pattern}, {})",
                            n == "strip_prefix"
                        ))
                    }
                    ("unwrap_or", 1)
                        if self.infer(&m.receiver) == Some("Option<str>")
                            && (matches!(&m.args[0], Expr::Path(_) | Expr::Lit(_))
                                || matches!(&m.args[0],Expr::Reference(r) if r.mutability.is_none() && self.infer(&r.expr)==Some("str"))) =>
                    {
                        Ok(format!("({a} ?? {}).clone()", self.arg(&m.args[0])?))
                    }
                    ("or_else", 1) if self.infer(&m.receiver) == Some("Option<str>") => {
                        let Expr::Closure(c) = &m.args[0] else {
                            return Err("expected option closure".into());
                        };
                        if !c.inputs.is_empty()
                            || c.asyncness.is_some()
                            || !c.attrs.is_empty()
                            || self.infer(&c.body) != Some("Option<str>")
                            || !matches!(&*c.body,Expr::MethodCall(call)
                                if (call.method=="strip_prefix" || call.method=="strip_suffix")
                                    && matches!(&*call.receiver,Expr::Path(_))
                                    && call.args.len()==1
                                    && matches!(&call.args[0],Expr::Path(_)|Expr::Lit(_)))
                        {
                            return Err("unsupported option fallback".into());
                        }
                        // Preserve lazy selection and evaluate the first receiver only once.
                        Ok(format!(
                            "(if {a} is .Some(affix_value) {{ rust_some_affix(affix_value) }} else {{ {} }})",
                            self.arg(&c.body)?
                        ))
                    }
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
                    ("trim_start", 0) if self.infer(&m.receiver) == Some("str") => {
                        Ok(format!("rust_trim_start({a})"))
                    }
                    ("is_none" | "is_some", 0)
                        if self
                            .infer(&m.receiver)
                            .is_some_and(|t| t.starts_with("Option<")) =>
                    {
                        let absent = format!("({a} is .None)");
                        if n == "is_some" {
                            Ok(format!("(!{absent})"))
                        } else {
                            Ok(absent)
                        }
                    }
                    ("trim" | "trim_end", 0) => {
                        Ok(format!("rust_trim_space({a}, {})", n == "trim"))
                    }
                    ("sort_unstable" | "dedup", 0) => Ok(format!("{a}.{n}()")),
                    ("get_or_insert", 1) => Ok(format!(
                        "if {a} is .None {{ {a} = .Some({}) }}",
                        self.arg(&m.args[0])?
                    )),
                    ("push", 1)
                        if self
                            .infer(&m.receiver)
                            .is_some_and(|t| t.starts_with("Vec<")) =>
                    {
                        Ok(format!("{a}.push({})", self.arg(&m.args[0])?))
                    }
                    ("is_char_boundary", 1) if self.infer(&m.receiver) == Some("str") => {
                        Ok(format!("{a}.is_char_boundary({})", self.arg(&m.args[0])?))
                    }
                    ("min", 1) if self.infer(&m.receiver) == Some("u64") => {
                        Ok(format!("rust_min({a}, {})", self.arg(&m.args[0])?))
                    }
                    ("max", 1) if self.infer(&m.receiver) == Some("i32") => {
                        Ok(format!("rust_i32_max({a}, {})", self.arg(&m.args[0])?))
                    }
                    ("max", 1) if self.infer(&m.receiver) == Some("i64") => {
                        Ok(format!("rust_signed_max({a}, {})", self.arg(&m.args[0])?))
                    }
                    ("max", 1) => Ok(format!("rust_max({a}, {})", self.arg(&m.args[0])?)),
                    ("as_millis", 0) => Ok(format!("({a}.ns / 1000000)")),
                    ("into", 0)
                        if matches!(&*m.receiver,Expr::Path(p) if p.path.get_ident().is_some_and(|i|self.into_strings.contains(&i.to_string())))
                            && m.turbofish.is_none() =>
                    {
                        Ok(format!("{a}.clone()"))
                    }
                    ("to_string" | "to_owned", 0) if matches!(&*m.receiver,Expr::Lit(l) if matches!(l.lit,Lit::Str(_))) => {
                        Ok(a)
                    }
                    ("to_string", 0)
                        if matches!(
                            self.infer(&m.receiver),
                            Some("u64" | "u16" | "u8" | "u32" | "i32" | "i64" | "bool")
                        ) =>
                    {
                        Ok(format!("\"${{{a}}}\""))
                    }
                    ("to_string", 0) => Ok(format!("{a}.clone()")),
                    ("replace", 2) => Ok(format!(
                        "{a}.replace({}, {})",
                        match &m.args[0] {
                            Expr::Lit(l) if let Lit::Char(c) = &l.lit =>
                                quoted(&c.value().to_string()),
                            x => self.arg(x)?,
                        },
                        self.arg(&m.args[1])?
                    )),
                    ("trim_matches", 1)
                        if let Expr::Lit(l) = &m.args[0]
                            && let Lit::Char(c) = &l.lit =>
                    {
                        Ok(format!(
                            "{a}.trim_matches({})",
                            quoted(&c.value().to_string())
                        ))
                    }
                    (
                        "is_ascii_digit"
                        | "is_ascii_lowercase"
                        | "is_ascii_uppercase"
                        | "is_ascii_alphabetic"
                        | "is_ascii_alphanumeric",
                        0,
                    ) => {
                        let input = if self.infer(&m.receiver) == Some("u8") {
                            format!("({a}).to_u32()")
                        } else {
                            a
                        };
                        if n == "is_ascii_alphanumeric" {
                            Ok(format!("rust_ascii_alphanumeric({input})"))
                        } else {
                            Ok(format!("rust_{n}({input})"))
                        }
                    }
                    ("to_ascii_lowercase", 0) if self.infer(&m.receiver) == Some("str") => {
                        Ok(format!("std.text.ascii_lower_str({a})"))
                    }
                    ("to_ascii_lowercase", 0) => Ok(format!("rust_ascii_lower({a})")),
                    ("push", 1) => {
                        let v = match &m.args[0] {
                            Expr::Lit(l) if let Lit::Char(c) = &l.lit => {
                                (c.value() as u32).to_string()
                            }
                            x => self.arg(x)?,
                        };
                        Ok(format!("std.text.push_scalar(mut {a}, {v})"))
                    }
                    ("then_some", 1) if matches!(&m.args[0],Expr::Path(p) if p.path.get_ident().is_some_and(|v|self.locals.contains(&v.to_string()))) =>
                    {
                        let value = self.expr(&m.args[0])?;
                        Ok(format!("if {a} {{ .Some({value}) }} else {{ .None }}"))
                    }
                    ("take", 0)
                        if self
                            .infer(&m.receiver)
                            .is_some_and(|t| t.starts_with("Option<")) =>
                    {
                        Ok(format!("std.mem.take(mut {a})"))
                    }
                    ("clear", 0) if self.infer(&m.receiver) == Some("str") => {
                        Ok(format!("{a}.clear()"))
                    }
                    ("clone", 0)
                        if matches!(&*m.receiver, Expr::Field(_))
                            && self.infer(&m.receiver).is_some() =>
                    {
                        Ok(format!("{a}.clone()"))
                    }
                    ("clone", 0) if self.infer(&m.receiver) == Some("str") => {
                        Ok(format!("{a}.clone()"))
                    }
                    ("as_ref", 0) if self.infer(&m.receiver) == Some("str") => Ok(a),
                    ("insert", 1) if self.infer(&m.receiver) == Some("Map<str, bool>") => {
                        Ok(format!("{a}.insert({}, true)", self.expr(&m.args[0])?))
                    }
                    ("clone", 0) if matches!(&*m.receiver,Expr::Path(p) if p.path.get_ident().is_some_and(|n|self.locals.contains(&n.to_string()))) => {
                        Ok(format!("{a}.clone()"))
                    }
                    ("as_str", 0) if self.infer(&m.receiver) == Some("str") => Ok(a),
                    ("contains_key", 1) if self.infer(&m.receiver) == Some("Map<str, str>") => {
                        Ok(format!("{a}.contains({})", self.arg(&m.args[0])?))
                    }
                    ("contains", 1) if self.infer(&m.receiver) == Some("Map<str, bool>") => {
                        Ok(format!("{a}.contains({})", self.arg(&m.args[0])?))
                    }
                    ("get", 1) if self.infer(&m.receiver) == Some("Map<str, str>") => {
                        Ok(format!("{a}.get_cloned({})", self.arg(&m.args[0])?))
                    }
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
                        "{a}.{n}({}){}",
                        m.args
                            .iter()
                            .map(|x| self.call_arg(x))
                            .collect::<Result<Vec<_>>>()?
                            .join(", "),
                        if self.effects.provider.contains(&format!(".{n}")) {
                            "?"
                        } else {
                            ""
                        }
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
                let ch = child.bind_scalar(&t.elems[1])?;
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
                while let Some(index) = rest.find(['{', '}']) {
                    let before = &rest[..index];
                    let literal = quoted(before);
                    out.push_str(&literal[1..literal.len() - 1]);
                    rest = &rest[index..];
                    if rest.starts_with("{{") || rest.starts_with("}}") {
                        out.push(rest.as_bytes()[0] as char);
                        rest = &rest[2..];
                        continue;
                    }
                    let tail = rest.strip_prefix('{').ok_or("unmatched brace")?;
                    let (placeholder, after) = tail.split_once('}').ok_or("invalid format")?;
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
                        "02" if self.local_types.get(key).is_some_and(|k| k == "u64") => {
                            format!("rust_unsigned_pad({val})")
                        }
                        "02" => format!("rust_pad_two({val})"),
                        ".2" => format!("std.text.fmt_f64_fixed_ties_even({val}, 2)"),
                        _ => return Err(format!("unsupported format {spec}")),
                    };
                    out.push_str(&format!("${{{formatted}}}"));
                    rest = after;
                }
                if rest.contains('}') || args.next().is_some() {
                    return Err("invalid format".into());
                }
                let literal = quoted(rest);
                out.push_str(&literal[1..literal.len() - 1]);
                Ok(format!("\"{out}\""))
            }
            _ => Err("unsupported module expression".into()),
        }
    }
    pub(super) fn definition(
        mut self,
        s: &syn::Signature,
        b: &Block,
        owner: Option<&str>,
    ) -> Result<String> {
        if let Some(sig) = crate::maps::specialize(s) {
            return self.definition(&sig, b, owner);
        }
        if s.asyncness.is_some()
            || s.unsafety.is_some()
            || s.variadic.is_some()
            || s.abi.is_some()
            || !s.generics.params.is_empty()
            || s.generics.where_clause.is_some()
        {
            return Err("unsupported function signature".into());
        }
        self.owner = owner.map(str::to_owned);
        let mut args = vec![];
        let associated = owner
            .and_then(|name| {
                self.associated
                    .get(&(name.split('<').next()?.to_string(), s.ident.to_string()))
            })
            .cloned();
        for (index, a) in s.inputs.iter().enumerate() {
            match a {
                FnArg::Receiver(r)
                    if (r.reference.is_some()
                        || self.associated_output.is_some()
                        || owner.is_some_and(|n| self.variants.contains_key(n)))
                        && (r.mutability.is_none() || r.reference.is_some())
                        && r.colon_token.is_none() =>
                {
                    self.consumes_self = r.reference.is_none() && self.associated_output.is_some();
                    let modifier = if self.consumes_self {
                        "move "
                    } else if r.mutability.is_some() {
                        "mut "
                    } else {
                        ""
                    };
                    args.push(format!("{modifier}v_self: {}", owner.ok_or("receiver")?));
                    self.locals.insert("self".into());
                }
                FnArg::Typed(a) => {
                    let key = name(&a.pat)?;
                    self.read_params.insert(key.clone());
                    if let Type::Reference(r) = &*a.ty
                        && r.mutability.is_some()
                    {
                        let t = crate::generic::resolve(
                            &r.elem,
                            &self.types,
                            &[],
                            &self.generic_records,
                        )?;
                        if !t.starts_with("Vec<")
                            && !self
                                .generic_records
                                .contains_key(t.split('<').next().unwrap())
                        {
                            return Err("expected mutable vector or record".into());
                        }
                        self.local_types.insert(key.clone(), t.clone());
                        self.locals.insert(key.clone());
                        self.mutable_inputs.insert(key.clone());
                        args.push(format!("mut v_{key}: {t}"));
                        continue;
                    }
                    let input = match &*a.ty {
                        Type::Reference(r)
                            if r.mutability.is_none()
                                && matches!(&*r.elem,Type::Path(p) if p.path.get_ident().is_some_and(|i|self.types.contains(&i.to_string()))) =>
                        {
                            &*r.elem
                        }
                        other => other,
                    };
                    let t = if matches!(input,Type::ImplTrait(bounds) if quote::ToTokens::to_token_stream(bounds).to_string().replace(' ',"")=="implInto<String>")
                    {
                        self.into_strings.insert(key.clone());
                        "str".into()
                    } else {
                        module_type(input, &self.types, self.owner.as_deref()).or_else(|error| {
                            if self.generic_records.is_empty() {
                                return Err(error);
                            }
                            crate::generic::resolve(input, &self.types, &[], &self.generic_records)
                        })?
                    };
                    self.local_types.insert(key.clone(), t.clone());
                    if t == "str" {
                        self.borrowed_strings.insert(key.clone());
                    }
                    self.locals.insert(key.clone());
                    let consumed =
                        owner.is_none() && t.starts_with("Vec<") && b.stmts.iter().any(|stmt| {
                            let Stmt::Expr(Expr::ForLoop(f), _) = stmt else {
                                return false;
                            };
                            matches!(&*f.pat, Pat::Ident(_))
                                && matches!(&*f.expr,Expr::Path(p) if p.path.is_ident(key.as_str()))
                        });
                    if consumed
                        || (self.associated_output.is_some() && self.types.contains(&t))
                        || associated
                            .as_ref()
                            .is_some_and(|sig| sig.owned_vectors.contains(&index))
                    {
                        self.moved_params.insert(key.clone());
                        args.push(format!("move v_{key}: {t}"));
                    } else {
                        args.push(format!("v_{key}: {t}"));
                    }
                }
                _ => return Err("unsupported argument".into()),
            }
        }
        let result = match &s.output {
            ReturnType::Type(_, t) => format!(
                " -> {}",
                module_type(t, &self.types, self.owner.as_deref()).or_else(|error| {
                    if self.generic_records.is_empty() {
                        return Err(error);
                    }
                    crate::generic::resolve(t, &self.types, &[], &self.generic_records)
                })?
            ),
            _ => String::new(),
        };
        if let Some(Stmt::Expr(Expr::Path(p), None)) = b.stmts.last()
            && let Some(id) = p.path.get_ident()
            && let Some(ty) = result.strip_prefix(" -> ")
        {
            self.returned_local = Some((id.to_string(), ty.into()));
        }
        self.result_return = result.starts_with(" -> Result<");
        let (prefix, params) = match owner {
            Some(full) if let Some((name, args)) = full.split_once('<') => {
                (format!("{name}."), format!("<{args}"))
            }
            Some(name) => (format!("{name}."), String::new()),
            None => (String::new(), String::new()),
        };
        let effect_key = if owner.is_some() {
            format!(".{}", s.ident)
        } else {
            s.ident.to_string()
        };
        let mut caps = vec![];
        if self.effects.env.contains(&effect_key) {
            caps.push("std.sys.Env".to_string());
        }
        if self.effects.stdio.contains(&effect_key) {
            caps.push("std.sys.Stdio".to_string());
        }
        let mut errors = String::new();
        if self.effects.provider.contains(&effect_key) {
            let ns = crate::effects::PROVIDER_NS;
            caps.push(format!("{ns}.Rustls"));
            errors = format!(" fails {{ {ns}.ProviderError }}");
        }
        let effects = if caps.is_empty() {
            String::new()
        } else {
            format!(" needs {{ {} }}{errors}", caps.join(", "))
        };
        Ok(format!(
            "pub fn {prefix}{}{params}({}){result}{effects} {}",
            s.ident,
            args.join(", "),
            self.statements(b)?
        ))
    }
}

pub fn translate_module(file: &syn::File, ns: &str) -> Result<String> {
    if file.items.iter().any(|item| {
        matches!(item, Item::Trait(_))
            || matches!(item,Item::Struct(s) if !s.generics.params.is_empty())
            || matches!(item,Item::Enum(e) if !e.generics.params.is_empty())
    }) {
        return crate::generic::translate(file, ns);
    }
    translate_with_char_binding(file, ns, None)
}
pub fn translate_with_char_binding(
    file: &syn::File,
    ns: &str,
    binding: Option<&str>,
) -> Result<String> {
    translate_linked(file, ns, binding, &BTreeMap::new())
}

pub fn translate_linked(
    file: &syn::File,
    ns: &str,
    binding: Option<&str>,
    imports: &BTreeMap<String, (String, usize)>,
) -> Result<String> {
    translate_unit(
        file,
        ns,
        binding,
        imports,
        false,
        &Effects::default(),
        false,
    )
}

pub fn translate_program(
    file: &syn::File,
    ns: &str,
    imports: &BTreeMap<String, (String, usize)>,
) -> Result<String> {
    translate_unit(file, ns, None, imports, true, &Effects::default(), false)
}

// Only statically known immutable string lists can be expanded in searches.
// Collect literals first so referring to a later constant works as in Rust.
fn static_strings(
    c: &syn::ItemConst,
    literals: &BTreeMap<String, String>,
) -> Result<Option<Vec<String>>> {
    let Type::Reference(slice) = &*c.ty else {
        return Ok(None);
    };
    let Type::Slice(items) = &*slice.elem else {
        return Ok(None);
    };
    if slice.mutability.is_some() || ty(&items.elem).as_deref() != Ok("str") {
        return Ok(None);
    }
    if !c.attrs.iter().all(|a| a.path().is_ident("doc")) {
        return Err("unsupported string table attribute".into());
    }
    let Expr::Reference(r) = &*c.expr else {
        return Err("expected borrowed string list".into());
    };
    let Expr::Array(values) = &*r.expr else {
        return Err("expected literal string list".into());
    };
    if r.mutability.is_some() || !r.attrs.is_empty() || !values.attrs.is_empty() {
        return Err("unsupported array reference".into());
    }
    values
        .elems
        .iter()
        .map(|v| match v {
            Expr::Lit(l)
                if l.attrs.is_empty()
                    && let Lit::Str(s) = &l.lit =>
            {
                Ok(quoted(&s.value()))
            }
            Expr::Path(p)
                if p.attrs.is_empty()
                    && p.qself.is_none()
                    && let Some(id) = p.path.get_ident() =>
            {
                literals
                    .get(&id.to_string())
                    .cloned()
                    .ok_or_else(|| format!("unresolved string constant {id}"))
            }
            _ => Err("unsupported string table entry".into()),
        })
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

pub(super) fn translate_unit(
    file: &syn::File,
    ns: &str,
    binding: Option<&str>,
    imports: &BTreeMap<String, (String, usize)>,
    program: bool,
    effects: &Effects,
    unicode17: bool,
) -> Result<String> {
    if program
        && file
            .items
            .iter()
            .filter(|i| matches!(i,Item::Fn(f) if f.sig.ident=="main"))
            .count()
            != 1
    {
        return Err("expected a main function".into());
    }
    if let Some(name) = binding {
        let matches=file.items.iter().filter(|item| {
            let Item::Fn(f)=item else {return false};
            f.sig.ident==name && f.sig.inputs.len()==1 &&
            matches!(&f.sig.inputs[0],FnArg::Typed(a) if matches!(&*a.ty,Type::Path(p) if p.path.is_ident("char"))) &&
            f.sig.asyncness.is_none() && f.sig.unsafety.is_none() && f.sig.generics.params.is_empty() && matches!(&f.sig.output,ReturnType::Type(_, t) if matches!(&**t,Type::Path(p) if p.path.segments.last().is_some_and(|n|n.ident=="ToLowercase"||n.ident=="ToUppercase")))
        }).count();
        if matches != 1 {
            return Err("expected one bound character function".into());
        }
    }
    struct AttributeCheck(Option<String>);
    impl<'a> syn::visit::Visit<'a> for AttributeCheck {
        fn visit_item_struct(&mut self, s: &'a syn::ItemStruct) {
            for a in &s.attrs {
                if a.path().is_ident("derive")
                    && a.parse_args_with(
                        syn::punctuated::Punctuated::<syn::Ident, syn::Token![,]>::parse_terminated,
                    )
                    .is_ok_and(|ids| {
                        ids.iter().all(|i| {
                            matches!(
                                i.to_string().as_str(),
                                "Debug" | "Clone" | "PartialEq" | "Eq" | "Copy"
                            )
                        })
                    })
                {
                    continue;
                }
                self.visit_attribute(a)
            }
            for f in &s.fields {
                self.visit_field(f)
            }
        }
        fn visit_item_enum(&mut self, e: &'a syn::ItemEnum) {
            for attr in &e.attrs {
                if attr.path().is_ident("derive") && attr.parse_args_with(syn::punctuated::Punctuated::<syn::Ident,syn::Token![,]>::parse_terminated).is_ok_and(|ids|ids.iter().all(|n|matches!(n.to_string().as_str(),"Debug"|"Clone"|"Copy"|"Eq"|"PartialEq"|"Ord"|"PartialOrd"|"Hash"))){continue}
                self.visit_attribute(attr);
            }
            for v in &e.variants {
                self.visit_variant(v);
            }
        }
        fn visit_attribute(&mut self, a: &'a syn::Attribute) {
            // A crate-level Rust expansion depth limit has no runtime effect.
            if a.path().is_ident("recursion_limit")
                && matches!(a.style, syn::AttrStyle::Inner(_))
                && let syn::Meta::NameValue(m) = &a.meta
                && let Expr::Lit(l) = &m.value
                && let Lit::Str(limit) = &l.lit
                && limit.value().parse::<usize>().is_ok()
            {
                return;
            }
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
    sc.unicode17 = unicode17;
    sc.imports.clone_from(imports);
    sc.effects.clone_from(effects);
    fn process_import(u: &syn::ItemUse) -> Option<&'static str> {
        if !matches!(u.vis, syn::Visibility::Inherited) {
            return None;
        }
        let syn::UseTree::Path(std) = &u.tree else {
            return None;
        };
        let syn::UseTree::Path(module) = &*std.tree else {
            return None;
        };
        let syn::UseTree::Name(name) = &*module.tree else {
            return None;
        };
        if std.ident != "std" {
            return None;
        }
        match (
            module.ident.to_string().as_str(),
            name.ident.to_string().as_str(),
        ) {
            ("process", "Command") => Some("std::process::Command"),
            ("ffi", "OsStr") => Some("std::ffi::OsStr"),
            _ => None,
        }
    }
    for item in &file.items {
        if let Item::Use(u) = item
            && let Some(name) = process_import(u)
        {
            sc.types.insert(name.into());
        }
    }
    sc.full = true;
    let strings = string_constants(file, &mut sc)?;
    for item in &file.items {
        if let Item::Const(c) = item
            && let Some(values) = static_strings(c, &strings)?
        {
            let id = c.ident.to_string();
            if sc.constants.contains_key(&id) || sc.arrays.insert(id.clone(), values).is_some() {
                return Err(format!("duplicate string table {id}"));
            }
        }
    }
    sc.char_binding = binding.map(str::to_owned);
    for item in &file.items {
        match item {
            Item::Enum(e)
                if e.generics.params.is_empty()
                    && e.generics.where_clause.is_none()
                    && !e.variants.is_empty()
                    && e.variants.iter().all(|v| v.discriminant.is_none()) =>
            {
                let name = e.ident.to_string();
                let variants = e
                    .variants
                    .iter()
                    .map(|v| v.ident.to_string())
                    .collect::<BTreeSet<_>>();
                if !sc.types.insert(name.clone()) || variants.len() != e.variants.len() {
                    return Err("duplicate enum definition".into());
                }
                sc.variants.insert(name, variants);
            }
            Item::Struct(s) => {
                sc.types.insert(s.ident.to_string());
            }
            Item::Fn(f) => {
                if imports.contains_key(&f.sig.ident.to_string()) {
                    return Err("import shadows definition".into());
                }
                if !program || f.sig.ident != "main" {
                    sc.functions.insert(f.sig.ident.to_string());
                }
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
    for item in &file.items {
        if let Item::Fn(f) = item
            && let ReturnType::Type(_, t) = &f.sig.output
            && let Type::Path(p) = &**t
            && p.path.segments.len() == 1
            && p.path.segments[0].ident == "Result"
            && let PathArguments::AngleBracketed(args) = &p.path.segments[0].arguments
            && let Some(GenericArgument::Type(ok)) = args.args.first()
            && let Ok(ty) = module_type(ok, &sc.types, None)
        {
            sc.ok_types.insert(f.sig.ident.to_string(), ty);
        }
        if let Item::Struct(s) = item {
            for f in &s.fields {
                if let Some(k) = &f.ident
                    && let Ok(ty) = module_type(&f.ty, &sc.types, None)
                {
                    sc.field_types
                        .insert((s.ident.to_string(), k.to_string()), ty);
                }
            }
        }
    }
    let mut defs = vec![];
    for item in &file.items {
        if let Item::Enum(e) = item
            && sc.variants.contains_key(&e.ident.to_string())
        {
            defs.push(sc.register_payloads(e)?);
        }
    }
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
            Item::Const(c) if let Some(value) = strings.get(&c.ident.to_string()) => defs.push(
                format!("pub fn rust_const_{}() -> str {{ {value} }}", c.ident),
            ),
            Item::Const(c) if let Some(values) = sc.arrays.get(&c.ident.to_string()) => {
                defs.push(format!(
                    "pub fn rust_const_{}() -> Vec<str> {{ [{}] }}",
                    c.ident,
                    values.join(", ")
                ))
            }
            Item::Const(c) if sc.constants.contains_key(&c.ident.to_string()) => {}
            Item::Struct(s)
                if s.generics.params.is_empty() && matches!(&s.fields, Fields::Named(_)) =>
            {
                let mut fields = vec![];
                for f in &s.fields {
                    fields.push(format!(
                        "pub {}: {}",
                        f.ident.as_ref().unwrap(),
                        module_type(&f.ty, &sc.types, None)?
                    ))
                }
                let copy=s.attrs.iter().any(|a|a.path().is_ident("derive")&&a.parse_args_with(syn::punctuated::Punctuated::<syn::Ident,syn::Token![,]>::parse_terminated).is_ok_and(|items|items.iter().any(|i|i=="Copy")));
                let derive = if copy { "@derive(Copy) " } else { "" };
                defs.push(format!(
                    "{derive}pub struct {} {{ {} }}",
                    s.ident,
                    fields.join(", ")
                ))
            }
            Item::Fn(f) if program && f.sig.ident == "main" => {
                let sig = &f.sig;
                if sig.asyncness.is_some()
                    || sig.abi.is_some()
                    || sig.unsafety.is_some()
                    || sig.constness.is_some()
                    || sig.variadic.is_some()
                    || !sig.inputs.is_empty()
                    || !sig.generics.params.is_empty()
                    || sig.generics.where_clause.is_some()
                    || !matches!(sig.output, ReturnType::Default)
                {
                    return Err("unsupported main signature".into());
                }
                let mut body = (*f.block).clone();
                if body.stmts.iter().any(|s| {
                    if let Stmt::Expr(Expr::Call(call), _) = s
                        && crate::effects::call_id(call)
                            .is_some_and(|name| sc.effects.provider.contains(&name))
                    {
                        return false;
                    }
                    !matches!(
                        s,
                        Stmt::Local(_) | Stmt::Macro(_) | Stmt::Expr(Expr::Macro(_), _)
                    )
                }) {
                    return Err("unsupported entry statement".into());
                }
                body.stmts.push(Stmt::Expr(syn::parse_quote!(0), None));
                let mut entry = sc.clone();
                entry.entry = true;
                entry.functions.remove("main");
                let body = entry.statements(&body)?;
                let env = if effects.env.contains("main") {
                    ", std.sys.Env"
                } else {
                    ""
                };
                if effects.provider.contains("main") {
                    defs.push(crate::effects::entry(&body, env));
                } else {
                    defs.push(format!("pub fn main() -> u8 needs {{ std.sys.Stdio{env} }} fails {{ std.sys.IoError }} {body}"));
                }
            }
            Item::Fn(f) if binding.is_some_and(|n| f.sig.ident == n) => {}
            Item::Fn(f) => {
                let mut local = sc.clone();
                for stmt in &f.block.stmts {
                    if let Stmt::Item(Item::Fn(nested)) = stmt {
                        if !local.functions.insert(nested.sig.ident.to_string()) {
                            return Err("nested name conflict".into());
                        }
                        defs.push(sc.clone().definition(&nested.sig, &nested.block, None)?);
                    }
                }
                defs.push(
                    local
                        .definition(&f.sig, &f.block, None)
                        .map_err(|e| format!("{}: {e}", f.sig.ident))?,
                );
            }
            Item::Impl(i) if i.trait_.is_none() && i.generics.params.is_empty() => {
                let owner = module_type(&i.self_ty, &sc.types, None)?;
                for m in &i.items {
                    let ImplItem::Fn(f) = m else {
                        return Err("unsupported impl item".into());
                    };
                    defs.push(
                        sc.clone()
                            .definition(&f.sig, &f.block, Some(&owner))
                            .map_err(|e| format!("{owner}.{}: {e}", f.sig.ident))?,
                    )
                }
            }
            Item::Use(u) if process_import(u).is_some() => {}
            Item::Use(_) => return Err("unresolved import".into()),
            Item::Mod(_) => return Err("external or nested module".into()),
            Item::Enum(e) if sc.variants.contains_key(&e.ident.to_string()) => {}
            Item::Enum(_) => return Err("enum".into()),
            Item::Trait(_) => return Err("trait".into()),
            Item::Macro(_) => return Err("item macro".into()),
            _ => return Err("unsupported module item".into()),
        }
    }
    Ok(assemble(ns, &defs))
}
pub(super) fn assemble(ns: &str, defs: &[String]) -> String {
    let mut out = format!("namespace {ns}\n\n{}\n", defs.join("\n\n"));
    for (symbol, definition) in [
        (
            "rust_unicode17_alpha(",
            include_str!("unicode17_alpha.blood"),
        ),
        ("rust_from_utf8(", crate::utf8::RUNTIME),
        (
            "rust_sorted_keys",
            "priv fn rust_sorted_keys(move keys: Vec<str>) -> Vec<str> { keys.sort(); move keys }",
        ),
        (
            "rust_map_replace",
            r#"priv fn rust_map_replace(mut m: Map<str, str>, k: str, v: str) -> bool {
    let existed = m.contains(k)
    m.insert(k.clone(), v.clone())
    existed
}"#,
        ),
        (
            "rust_first_scalar",
            r#"priv fn rust_first_scalar(s: str) -> Option<u32> {
    if s.is_empty() { return .None }
    .Some(std.text.scalar_at(s, 0))
}"#,
        ),
        (
            "rust_command",
            r#"priv fn rust_command(program: [u8]) -> std.sys.RawCommand {
    let name = std.bytes.Bytes.new()
    name.push_bytes(program)
    let argv = Vec.new<std.bytes.Bytes>()
    argv.push(move name)
    std.sys.RawCommand.new(move argv)
}"#,
        ),
        (
            "rust_take_chars",
            r#"priv fn rust_take_chars(s: str, count: u64) -> str {
    if count >= s.len() { return s.clone() }
    let end: u64 = 0
    let n: u64 = 0
    while n < count && end < s.len() {
        let lead = s.byte(end)
        end += if lead < 128 { 1 } else if lead < 224 { 2 } else if lead < 240 { 3 } else { 4 }
        n += 1
    }
    s[0..end].clone()
}"#,
        ),
        (
            "rust_inclusive_lines",
            r#"priv fn rust_inclusive_lines(s: str) -> Vec<str> {
    let result = Vec.new<str>()
    let start: u64 = 0
    for i in 0..s.len() {
        if s.byte(i) == 10 { result.push(s[start..i + 1].clone()); start = i + 1 }
    }
    if start < s.len() { result.push(s[start..s.len()].clone()) }
    result
}"#,
        ),
        (
            "rust_i32_max",
            "priv fn rust_i32_max(a: i32, b: i32) -> i32 { if a > b { a } else { b } }",
        ),
        (
            "rust_unsigned_pad",
            r#"priv fn rust_unsigned_pad(n: u64) -> str { if n < 10 { "0$n" } else { "$n" } }"#,
        ),
        (
            "rust_signed_max",
            "priv fn rust_signed_max(a: i64, b: i64) -> i64 { if a > b { a } else { b } }",
        ),
        (
            "rust_sat_sub16",
            "priv fn rust_sat_sub16(a: u16, b: u16) -> u16 { if a < b { 0 } else { a - b } }",
        ),
        (
            "rust_is_ascii_lowercase",
            "priv fn rust_is_ascii_lowercase(c: u32) -> bool { c >= 97 && c <= 122 }",
        ),
        (
            "rust_is_ascii_uppercase",
            "priv fn rust_is_ascii_uppercase(c: u32) -> bool { c >= 65 && c <= 90 }",
        ),
        (
            "rust_is_ascii_digit",
            "priv fn rust_is_ascii_digit(c: u32) -> bool { c >= 48 && c <= 57 }",
        ),
        (
            "rust_is_ascii_alphabetic",
            "priv fn rust_is_ascii_alphabetic(c: u32) -> bool { (c >= 65 && c <= 90) || (c >= 97 && c <= 122) }",
        ),
        (
            "rust_ascii_alphanumeric",
            "priv fn rust_ascii_alphanumeric(c: u32) -> bool { (c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122) }",
        ),
        (
            "rust_ascii_lower",
            "priv fn rust_ascii_lower(c: u32) -> u32 { if c >= 65 && c <= 90 { c + 32 } else { c } }",
        ),
        (
            "rust_trim_start",
            "priv fn rust_trim_start(s: str) -> str { rust_trim_view(s,true,false).clone() }",
        ),
        (
            "rust_trim_space",
            "priv fn rust_trim_space(s: str, both: bool) -> str { rust_trim_view(s,both,true).clone() }",
        ),
        (
            "rust_trim_view(",
            include_str!("trim_view.blood").trim_end(),
        ),
        (
            "rust_min",
            "priv fn rust_min(a: u64, b: u64) -> u64 { if a < b { a } else { b } }",
        ),
        (
            "rust_max",
            "priv fn rust_max(a: u64, b: u64) -> u64 { if a > b { a } else { b } }",
        ),
        (
            "rust_equal_window",
            r#"priv fn rust_equal_window(lines: Vec<str>, start: u64, end: u64, pattern: Vec<str>) -> bool {
    if end < start || end > lines.len() || end - start != pattern.len() { return false }
    for i in 0..pattern.len() {
        if lines[start + i] != pattern[i] { return false }
    }
    true
}"#,
        ),
        (
            "rust_strip_affix",
            r#"priv fn rust_strip_affix(s: str, part: str, prefix: bool) -> Option<str> {
    if prefix && s.starts_with(part) { return .Some(s[part.len()..s.len()].clone()) }
    if !prefix && s.ends_with(part) { return .Some(s[0..s.len()-part.len()].clone()) }
    .None
}"#,
        ),
        (
            "rust_some_affix",
            r#"priv fn rust_some_affix(value: str) -> Option<str> {
    .Some(value.clone())
}"#,
        ),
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
            "@derive(Copy, std.Eq) pub struct RustU64Range { pub start: u64, pub end: u64 }",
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
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn compile(src: &str) -> Result<String> {
        translate_module(&syn::parse_file(src).unwrap(), "fixture")
    }
    #[test]
    fn compare_immediate_prefix_without_scanning_suffix() {
        let src = r#"fn clip(s:&str, n:usize)->String {
            let mut p:String=s.chars().take(n).collect();
            if p.chars().count()<s.chars().count() {p.push_str("...");}
            p
        }"#;
        let code = compile(src).unwrap();
        assert!(code.contains("rust_take_chars(v_s, v_n)"), "{code}");
        assert!(code.contains("v_p.len() < v_s.len()"), "{code}");
        assert!(!code.contains("char_count"));
        let changed = compile(&src.replace("if p.", r#"p.push_str("x"); if p."#)).unwrap();
        assert!(changed.contains("char_count()"));
        let other = compile(
            &src.replace("s:&str,", "s:&str, b:&str,")
                .replace("<s.chars()", "<b.chars()"),
        )
        .unwrap();
        assert!(other.contains("char_count()"));
    }
    #[test]
    fn scalar_and_unsigned_widening() {
        for iterator in [
            "ch in text.chars()",
            "(idx,ch) in text.chars().enumerate()",
            "(idx,ch) in text.char_indices()",
        ] {
            let out=compile(&format!("fn sum(text:&str)->usize {{let mut n:usize=0; for {iterator} {{n+=ch as usize;}} n}}")).unwrap();
            assert!(out.contains("(v_ch).to_u64()"), "{out}");
        }
        let out = compile("fn size(n:u16)->u64{n as u64}").unwrap();
        assert!(out.contains("(v_n).to_u64()"));
    }
    #[test]
    fn owned_string_constructor() {
        let out=compile(r#"struct Label { name:String, tags:Vec<String> } impl Label {
            fn new(name:impl Into<String>)->Self {Self{name:name.into(),tags:vec!["A".to_string(),"B".to_owned()]}}
            fn default_label()->Self { Self::new("label") }
        }"#).unwrap();
        assert!(out.contains("name: v_name.clone()"));
        assert!(out.contains(r#"tags: ["A", "B"]"#));
        assert!(out.contains(r#"Label.new("label")"#));
        assert!(compile("fn bad(x:&str)->u32{x.into()}").is_err());
        assert!(compile(r#"fn bad()->Vec<String>{vec!["x".to_string(); 3]}"#).is_err());
    }
    #[test]
    fn constructors_and_updates() {
        let out=compile("struct Header { model:String } impl Header {fn new(model:String)->Self { Self {model} } fn set(&mut self, name:&str){self.model=name.to_string();}}").unwrap();
        assert!(out.contains("Header.new(v_model: str) -> Header"));
        assert!(out.contains("Header.set(mut v_self: Header"));
        assert!(out.contains("v_self.model = v_name.clone()"));
        let out =
            compile("enum Mode {A} impl Mode { fn get()->Option<Self>{Some(Self::A)} }").unwrap();
        assert!(out.contains("Option<Mode>"));
        assert!(compile("fn free()->Self {Self::A}").is_err());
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

    #[test]
    fn string_patterns_and_concat() {
        let out = compile(
            r#"fn label(s:&str)->&'static str{ match s { "a"|"b"=>concat!("x","y"), _=>"z" } }"#,
        )
        .unwrap();
        assert!(out.contains(r#""b" => "xy""#));
        assert!(
            compile(r#"fn label(s:&str)->&str{match s { "a" if false=>"b", _=>s } }"#).is_err()
        );
    }
    #[test]
    fn nested_function_and_character_mapping() {
        let out=compile("fn outer(s:&str)->String{fn lower(t:&str)->String{t.trim().chars().map(|c|match c{'A'|'B'=>'x',o=>o}).collect::<String>()} lower(s)}").unwrap();
        assert!(out.contains("scalar == 65 || scalar == 66"));
        assert!(out.contains("priv fn rust_trim_space"));
        assert!(out.contains("priv fn rust_trim_view"));
        assert!(!out.contains("priv fn rust_utf8_width"));
    }
    #[test]
    fn trimmed_predicate_borrows_without_materializing() {
        let out = compile("fn blank(s:&str)->bool { s.trim().is_empty() }").unwrap();
        assert!(out.contains("rust_trim_view(v_s, true, true).is_empty()"));
        assert!(!out.contains(".clone()"));
    }
}

#[test]
fn rust_expansion_limit_is_not_a_conditional_attribute() {
    for (attr, ok) in [
        (r#"#![recursion_limit="256"]"#, true),
        (r#"#![recursion_limit="bad"]"#, false),
        ("#![cfg(test)]", false),
    ] {
        let file = syn::parse_file(&format!("{attr} fn f()->bool{{true}}")).unwrap();
        assert_eq!(translate_module(&file, "demo").is_ok(), ok);
    }
}

#[test]
fn string_constants_can_be_extracted_and_referenced() {
    let f = syn::parse_file(r#"const LABEL:&str="a$b"; fn label()->String{LABEL.to_string()}"#)
        .unwrap();
    let code = translate_module(&f, "demo").unwrap();
    assert!(code.contains("rust_const_LABEL()") && code.matches("a$$b").count() == 2);
}

#[test]
fn static_slice_can_reference_later_string_constants() {
    let f=syn::parse_file(r#"pub const NAMES:&[&str]=&["first",LAST,LAST];const LAST:&str="x$y";pub fn includes(s:&str)->bool{NAMES.contains(&s)}"#).unwrap();
    let code = translate_module(&f, "demo").unwrap();
    assert!(code.contains(r#"rust_const_NAMES() -> Vec<str> { ["first", "x$$y", "x$$y"] }"#));
    assert!(code.contains(r#"v_s == "x$$y""#));
    for bad in [
        r#"const LIST:&[&str]=&[MISSING];"#,
        r#"const LIST:&[&str]=&[other::NAME];"#,
        r#"const LIST:&[&str]=&[get()];"#,
    ] {
        assert!(translate_module(&syn::parse_file(bad).unwrap(), "demo").is_err());
    }
}
