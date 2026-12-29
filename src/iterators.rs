//! Bound collection traversal. Closure bodies have their own local scope.
use super::*;
use syn::{ExprMethodCall, RangeLimits};

pub fn translate_unicode17(file: &syn::File, ns: &str) -> Result<String> {
    module::translate_unit(
        file,
        ns,
        None,
        &BTreeMap::new(),
        false,
        &Effects::default(),
        true,
    )
}

impl Scope {
    fn predicate(&self, expr: &Expr, variable: &str) -> Result<String> {
        let Expr::Closure(c) = expr else {
            return Err("expected predicate closure".into());
        };
        if c.inputs.len() != 1 || c.asyncness.is_some() {
            return Err("closure arity or async".into());
        }
        let arg = match &c.inputs[0] {
            Pat::Reference(r) if r.mutability.is_none() => &*r.pat,
            p => p,
        };
        let mut local = self.clone();
        if variable == "octet" || variable == "scalar" {
            local.local_types.insert(
                name(arg)?,
                if variable == "octet" { "u8" } else { "u32" }.into(),
            );
        }
        local.renamed.insert(name(arg)?, variable.to_owned());
        let body = if let Expr::Block(b) = &*c.body
            && let [Stmt::Expr(e, None)] = b.block.stmts.as_slice()
        {
            e
        } else {
            &*c.body
        };
        local.expr(body)
    }
    // Count accepted scalars before expansion. Whole-string lowercasing
    // would incorrectly introduce context-dependent Greek final sigma.
    fn alphabetic_lowercase(&self, collect: &ExprMethodCall) -> Result<Option<String>> {
        use quote::{ToTokens, quote};
        if collect.method != "collect" {
            return Ok(None);
        }
        let Expr::MethodCall(flat) = &*collect.receiver else {
            return Ok(None);
        };
        let Expr::MethodCall(take) = &*flat.receiver else {
            return Ok(None);
        };
        let Expr::MethodCall(filter) = &*take.receiver else {
            return Ok(None);
        };
        let Expr::MethodCall(chars) = &*filter.receiver else {
            return Ok(None);
        };
        let Some(Expr::Closure(test)) = filter.args.first() else {
            return Ok(None);
        };
        let Some(Pat::Ident(arg)) = test.inputs.first() else {
            return Ok(None);
        };
        let Some(count) = take.args.first() else {
            return Ok(None);
        };
        let ident = &arg.ident;
        let input = &chars.receiver;
        let chain = quote!(#input.chars().filter(|#ident| #ident.is_alphabetic())
            .take(#count).flat_map(char::to_lowercase));
        let actual = collect.to_token_stream().to_string();
        if (actual != quote!(#chain.collect()).to_string()
            && actual != quote!(#chain.collect::<String>()).to_string())
            || self.infer(input) != Some("str")
        {
            return Ok(None);
        }
        let source = self.arg(input)?;
        let limit = self.expr(count)?;
        let predicate = if self.unicode17 {
            "rust_unicode17_alpha"
        } else {
            "std.text.is_alphabetic"
        };
        // U+0130 is the sole expanding lowercase scalar in Rust Unicode 17.
        Ok(Some(format!(
            r#"{{
    let remaining: u64 = {limit}
    let lowered = ""
    for ch in {source}.chars() {{
        if remaining == 0 {{ break }}
        if !{predicate}(ch) {{ continue }}
        remaining -= 1
        std.text.push_char(mut lowered, std.text.lower_char(ch))
        if ch == 304 {{ std.text.push_scalar(mut lowered, 775) }}
    }}
    lowered
}}"#
        )))
    }
    pub(super) fn iterator_chain(&self, m: &ExprMethodCall) -> Result<Option<String>> {
        if let Some(code) = self.alphabetic_lowercase(m)? {
            return Ok(Some(code));
        }
        if let Some(code) = self.reduction(m)? {
            return Ok(Some(code));
        }
        if m.method == "collect"
            && m.args.is_empty()
            && m.turbofish.is_none()
            && let Expr::MethodCall(map) = &*m.receiver
            && map.method == "map"
            && map.args.len() == 1
            && map.turbofish.is_none()
            && let Expr::MethodCall(iter) = &*map.receiver
            && iter.method == "into_iter"
            && iter.args.is_empty()
            && iter.turbofish.is_none()
            && let Expr::Closure(cl) = &map.args[0]
            && cl.inputs.len() == 1
            && cl.asyncness.is_none()
            && let Expr::Field(field) = &*cl.body
            && let syn::Member::Named(member) = &field.member
            && let Expr::Path(path) = &*field.base
            && path.path.is_ident(name(&cl.inputs[0])?.as_str())
        {
            let source = self.expr(&iter.receiver)?;
            return Ok(Some(format!(
                "{{ let projected = []; for element in move {source} {{ projected.push(move element.{member}) }}; move projected }}"
            )));
        }
        if matches!(m.method.to_string().as_str(), "any" | "all")
            && m.args.len() == 1
            && let Expr::MethodCall(bytes) = &*m.receiver
            && bytes.method == "bytes"
            && bytes.args.is_empty()
            && self.infer(&bytes.receiver) == Some("str")
            && matches!(&*bytes.receiver, Expr::Path(_))
        {
            let source = self.arg(&bytes.receiver)?;
            let cond = self.predicate(&m.args[0], "octet")?;
            let any = m.method == "any";
            let test = if any { cond } else { format!("!({cond})") };
            return Ok(Some(format!(
                "(for byte_index in 0..{source}.len() {{ let octet = {source}.byte(byte_index); if {test} {{ break {any} }} }} else {{ {} }})",
                !any
            )));
        }
        if m.method == "is_some_and"
            && m.args.len() == 1
            && let Expr::Path(f) = &m.args[0]
            && f.path.segments.len() == 2
            && f.path.segments[0].ident == "u8"
            && f.path.segments[1].ident == "is_ascii_alphanumeric"
            && let Expr::MethodCall(edge) = &*m.receiver
            && (edge.method == "first" || edge.method == "last")
            && edge.args.is_empty()
            && let Expr::MethodCall(bytes) = &*edge.receiver
            && bytes.method == "as_bytes"
            && bytes.args.is_empty()
            && self.infer(&bytes.receiver) == Some("str")
            && matches!(&*bytes.receiver, Expr::Path(_))
        {
            let source = self.arg(&bytes.receiver)?;
            let index = if edge.method == "first" {
                "0".into()
            } else {
                format!("{source}.len()-1")
            };
            return Ok(Some(format!(
                "(!{source}.is_empty() && rust_ascii_alphanumeric({source}.byte({index}).to_u32()))"
            )));
        }
        if m.method == "contains"
            && m.args.len() == 1
            && let Expr::Lit(l) = &*m.receiver
            && let Lit::ByteStr(list) = &l.lit
            && let Expr::Reference(r) = &m.args[0]
            && matches!(&*r.expr, Expr::Path(_))
            && r.mutability.is_none()
        {
            let value = self.arg(&r.expr)?;
            if list.value().len() > 64 {
                return Err("byte set too large".into());
            }
            return Ok(Some(
                list.value().iter().fold("false".to_owned(), |s, b| {
                    format!("({s} || {value} == {b})")
                }),
            ));
        }
        if m.method == "next"
            && m.args.is_empty()
            && let Expr::MethodCall(chars) = &*m.receiver
            && chars.method == "chars"
            && chars.args.is_empty()
        {
            return Ok(Some(format!(
                "rust_first_scalar({})",
                self.arg(&chars.receiver)?
            )));
        }
        if (m.method == "all" || m.method == "any")
            && m.args.len() == 1
            && let Expr::MethodCall(chars) = &*m.receiver
            && chars.method == "chars"
            && chars.args.is_empty()
        {
            let source = self.arg(&chars.receiver)?;
            let cond = self.predicate(&m.args[0], "scalar")?;
            let any = m.method == "any";
            let test = if any { cond } else { format!("!({cond})") };
            return Ok(Some(format!(
                "(for scalar in {source}.chars() {{ if {test} {{ break {any} }} }} else {{ {} }})",
                !any
            )));
        }
        if m.method == "count"
            && m.args.is_empty()
            && let Expr::MethodCall(chars) = &*m.receiver
            && chars.method == "chars"
            && chars.args.is_empty()
        {
            return Ok(Some(format!("{}.char_count()", self.arg(&chars.receiver)?)));
        }
        if m.method == "collect"
            && m.turbofish.is_none()
            && m.args.is_empty()
            && let Expr::MethodCall(take) = &*m.receiver
            && take.method == "take"
            && take.args.len() == 1
            && let Expr::MethodCall(chars) = &*take.receiver
            && chars.method == "chars"
            && chars.args.is_empty()
        {
            return Ok(Some(format!(
                "rust_take_chars({}, {})",
                self.arg(&chars.receiver)?,
                self.expr(&take.args[0])?
            )));
        }
        if m.method == "collect"
            && m.args.is_empty()
            && let Expr::MethodCall(split) = &*m.receiver
            && split.method == "split_inclusive"
            && split.args.len() == 1
            && let Expr::Lit(l) = &split.args[0]
            && let Lit::Char(c) = &l.lit
            && c.value() == '\n'
            && let Some(args) = &m.turbofish
            && args.args.len() == 1
            && matches!(&args.args[0],syn::GenericArgument::Type(Type::Path(p)) if p.path.segments.len()==1 && p.path.segments[0].ident=="Vec")
        {
            return Ok(Some(format!(
                "rust_inclusive_lines({})",
                self.expr(&split.receiver)?
            )));
        }
        if m.args.len() != 1 {
            return Ok(None);
        }
        if m.method == "is_some_and"
            && let Expr::MethodCall(get) = &*m.receiver
            && get.method == "get"
            && get.args.len() == 1
            && matches!(&*get.receiver, Expr::Path(_))
        {
            let values = self.expr(&get.receiver)?;
            let i = self.expr(&get.args[0])?;
            let cond = self.predicate(&m.args[0], &format!("{values}[check_idx]"))?;
            return Ok(Some(format!(
                "{{ let check_idx = {i}; check_idx < {values}.len() && ({cond}) }}"
            )));
        }
        if m.method == "unwrap_or"
            && let Expr::MethodCall(find) = &*m.receiver
            && find.method == "find"
            && find.args.len() == 1
            && let Expr::Paren(range) = &*find.receiver
            && let Expr::Range(r) = &*range.expr
            && matches!(r.limits, RangeLimits::HalfOpen(_))
        {
            let start = self.expr(r.start.as_ref().ok_or("range start")?)?;
            let end = self.expr(r.end.as_ref().ok_or("range end")?)?;
            let fallback = self.expr(&m.args[0])?;
            let cond = self.predicate(&find.args[0], "search_index")?;
            return Ok(Some(format!(
                "{{\n    let located = {fallback}\n    for search_index in {start}..{end} {{\n        if {cond} {{ located = search_index; break }}\n    }}\n    located\n}}"
            )));
        }
        if m.method == "any"
            && let Expr::MethodCall(it) = &*m.receiver
            && it.method == "iter"
            && it.args.is_empty()
            && let Expr::Index(idx) = &*it.receiver
            && let Expr::Range(r) = &*idx.index
            && matches!(r.limits, RangeLimits::HalfOpen(_))
        {
            let start = self.expr(r.start.as_ref().ok_or("slice start")?)?;
            let end = self.expr(r.end.as_ref().ok_or("slice end")?)?;
            let values = self.expr(&idx.expr)?;
            let cond = self.predicate(&m.args[0], &format!("{values}[search_index]"))?;
            return Ok(Some(format!(
                "{{\n    let matched = false\n    for search_index in {start}..{end} {{\n        if {cond} {{ matched = true; break }}\n    }}\n    matched\n}}"
            )));
        }
        Ok(None)
    }
}

// The comparison immediately after collecting a UTF-8 prefix can compare
// byte lengths. Both lengths grow strictly with every additional scalar.
// Restrict the source and bound to side-effect-free operands and never
// propagate the relationship past a statement that might mutate either.
pub(super) fn prefix_shorter(prev: &Stmt, cond: &Expr) -> Option<Expr> {
    use quote::{ToTokens, quote};
    let Stmt::Local(local) = prev else {
        return None;
    };
    let Pat::Type(typed) = &local.pat else {
        return None;
    };
    let Pat::Ident(binding) = &*typed.pat else {
        return None;
    };
    let Type::Path(ty) = &*typed.ty else {
        return None;
    };
    if !ty.path.is_ident("String") {
        return None;
    }
    let expr = &*local.init.as_ref()?.expr;
    let Expr::MethodCall(collect) = expr else {
        return None;
    };
    let Expr::MethodCall(take) = &*collect.receiver else {
        return None;
    };
    let Expr::MethodCall(chars) = &*take.receiver else {
        return None;
    };
    let Expr::Path(path) = &*chars.receiver else {
        return None;
    };
    let source = path.path.get_ident()?;
    let prefix = &binding.ident;
    let count = take.args.first()?;
    if !matches!(count, Expr::Path(_) | Expr::Lit(_))
        || expr.to_token_stream().to_string()
            != quote!(#source.chars().take(#count).collect()).to_string()
        || cond.to_token_stream().to_string()
            != quote!(#prefix.chars().count() < #source.chars().count()).to_string()
    {
        return None;
    }
    Some(syn::parse_quote!(#prefix.len() < #source.len()))
}
