//! Fuse borrowed vector reductions without allocating an intermediate iterator.
use super::*;
use syn::ExprMethodCall;

fn method<'a>(e: &'a Expr, id: &str, arity: usize) -> Option<&'a ExprMethodCall> {
    let Expr::MethodCall(m) = e else { return None };
    (m.method == id && m.turbofish.is_none() && m.args.len() == arity).then_some(m)
}

fn closure(e: &Expr, n: usize) -> Result<(&syn::ExprClosure, &Expr)> {
    let Expr::Closure(c) = e else {
        return Err("expected closure".into());
    };
    if c.asyncness.is_some() || c.inputs.len() != n || !matches!(c.output, ReturnType::Default) {
        return Err("unsupported reduction closure".into());
    }
    let body = match &*c.body {
        Expr::Block(b) if b.label.is_none() => match &b.block.stmts[..] {
            [Stmt::Expr(e, None)] => e,
            _ => return Err("expected one closure expression".into()),
        },
        e => e,
    };
    Ok((c, body))
}

fn bindings(p: &Pat) -> Result<Vec<String>> {
    let Pat::Tuple(t) = p else {
        return Err("expected tuple pattern".into());
    };
    let names = t.elems.iter().map(name).collect::<Result<Vec<_>>>()?;
    if names.iter().collect::<BTreeSet<_>>().len() != names.len() {
        return Err("duplicate tuple binding".into());
    }
    Ok(names)
}

fn variable(e: &Expr) -> Result<String> {
    if let Expr::Path(p) = e
        && let Some(id) = p.path.get_ident()
    {
        return Ok(id.to_string());
    }
    Err("expected comparison variable".into())
}

// Rust min_by keeps the first equal element. Compare subsequent keys only on ties.
fn precedes(e: &Expr, size: usize) -> Result<String> {
    let (c, mut body) = closure(e, 2)?;
    let left = bindings(&c.inputs[0])?;
    let right = bindings(&c.inputs[1])?;
    if left.len() != size || right.len() != size || left.iter().any(|x| right.contains(x)) {
        return Err("invalid ordering keys".into());
    }
    let mut keys = vec![];
    while let Some(then) = method(body, "then_with", 1) {
        keys.push(closure(&then.args[0], 0)?.1);
        body = &then.receiver;
    }
    keys.push(body);
    let mut test = String::new();
    for key in keys {
        let cmp = method(key, "cmp", 1).ok_or("expected cmp ordering")?;
        let a = variable(&cmp.receiver)?;
        let b = variable(&cmp.args[0])?;
        let (index, op) = left
            .iter()
            .zip(&right)
            .enumerate()
            .find_map(|(i, (x, y))| {
                if x == &a && y == &b {
                    Some((i, "<"))
                } else if x == &b && y == &a {
                    Some((i, ">"))
                } else {
                    None
                }
            })
            .ok_or("comparison must use corresponding keys")?;
        let tie = if test.is_empty() {
            String::new()
        } else {
            format!(" || (candidate{index} == best{index} && ({test}))")
        };
        test = format!("candidate{index} {op} best{index}{tie}");
    }
    Ok(test)
}

impl Scope {
    pub(super) fn reduction(&self, m: &ExprMethodCall) -> Result<Option<String>> {
        if m.args.len() != 1 || m.turbofish.is_some() {
            return Ok(None);
        }
        if matches!(m.method.to_string().as_str(), "any" | "all")
            && let Some(iter) = method(&m.receiver, "iter", 0)
            && self
                .infer(&iter.receiver)
                .is_some_and(|s| s.starts_with("Vec<"))
        {
            let source = self.vector_source(&iter.receiver)?;
            let (filter, expr) = closure(&m.args[0], 1)?;
            let mut local = self.clone();
            local
                .renamed
                .insert(name(&filter.inputs[0])?, "element".into());
            let predicate = local.expr(expr)?;
            let any = m.method == "any";
            let test = if any {
                predicate
            } else {
                format!("!({predicate})")
            };
            return Ok(Some(format!(
                "(for element in {source} {{ if {test} {{ break {any} }} }} else {{ {} }})",
                !any
            )));
        }
        if m.method == "map"
            && let Some(find) = method(&m.receiver, "find", 1)
            && let Some(iter) = method(&find.receiver, "iter", 0)
        {
            let source = self.vector_source(&iter.receiver)?;
            let (filter, expr) = closure(&find.args[0], 1)?;
            let (project, field) = closure(&m.args[0], 1)?;
            let mut local = self.clone();
            local
                .renamed
                .insert(name(&filter.inputs[0])?, "element".into());
            // Equality borrows the lookup key. Do not allocate a string per candidate.
            let predicate = if let Expr::Binary(b) = expr
                && matches!(b.op, BinOp::Eq(_))
            {
                format!("({} == {})", local.arg(&b.left)?, local.arg(&b.right)?)
            } else {
                local.expr(expr)?
            };
            let Expr::Field(f) = field else {
                return Err("expected field projection".into());
            };
            if variable(&f.base)? != name(&project.inputs[0])? {
                return Err("expected projection of found element".into());
            }
            let syn::Member::Named(member) = &f.member else {
                return Err("expected named field".into());
            };
            return Ok(Some(format!(
                "(for element in {source} {{ if {predicate} {{ break .Some(element.{member}.clone()) }} }} else {{ .None }})"
            )));
        }
        if m.method == "unwrap_or"
            && let Some(max) = method(&m.receiver, "max", 0)
            && let Some(map) = method(&max.receiver, "map", 1)
            && let Some(iter) = method(&map.receiver, "iter", 0)
            && matches!(&m.args[0],Expr::Lit(l) if matches!(&l.lit,Lit::Int(i) if i.base10_digits()=="0" && matches!(i.suffix(),""|"u64"|"usize")))
        {
            let source = self.vector_source(&iter.receiver)?;
            let (c, body) = closure(&map.args[0], 1)?;
            let mut local = self.clone();
            local.renamed.insert(name(&c.inputs[0])?, "element".into());
            if !matches!(body, Expr::Call(_) | Expr::Field(_) | Expr::MethodCall(_)) {
                return Err("unsupported unsigned mapper".into());
            }
            let value = local.expr(body)?;
            return Ok(Some(format!(
                "{{ let maximum: u64 = 0; for element in {source} {{ let mapped: u64 = {value}; if mapped > maximum {{ maximum = mapped }} }}; maximum }}"
            )));
        }
        if m.method != "map" {
            return Ok(None);
        }
        let Some(min) = method(&m.receiver, "min_by", 1) else {
            return Ok(None);
        };
        let filter = method(&min.receiver, "filter_map", 1).ok_or("expected filter_map")?;
        let enumerate = method(&filter.receiver, "enumerate", 0).ok_or("expected enumerate")?;
        let iter = method(&enumerate.receiver, "iter", 0).ok_or("expected iter")?;
        let source = self.vector_source(&iter.receiver)?;
        let (f, body) = closure(&filter.args[0], 1)?;
        let [idx, item]: [String; 2] = bindings(&f.inputs[0])?
            .try_into()
            .map_err(|_| "expected indexed item")?;
        let map = method(body, "map", 1).ok_or("expected optional key mapper")?;
        let find = method(&map.receiver, "find", 1).ok_or("expected literal search")?;
        if self.infer(&find.receiver) != Some("str") || !matches!(&*find.receiver, Expr::Path(_)) {
            return Err("expected string search".into());
        }
        let (make, tuple) = closure(&map.args[0], 1)?;
        let Expr::Tuple(tuple) = tuple else {
            return Err("expected tuple key".into());
        };
        let mut local = self.clone();
        local.renamed.insert(idx, "ordinal".into());
        local.renamed.insert(item, "element".into());
        let text = local.arg(&find.receiver)?;
        let needle = local.arg(&find.args[0])?;
        local
            .renamed
            .insert(name(&make.inputs[0])?, "position".into());
        let n = tuple.elems.len();
        let order = precedes(&min.args[0], n)?;
        let (project, output) = closure(&m.args[0], 1)?;
        let names = bindings(&project.inputs[0])?;
        if names.len() != n {
            return Err("wrong projection arity".into());
        }
        let Expr::Tuple(output) = output else {
            return Err("expected tuple projection".into());
        };
        let fields = output
            .elems
            .iter()
            .map(|e| {
                let field = variable(e)?;
                let i = names
                    .iter()
                    .position(|v| v == &field)
                    .ok_or("unknown output key")?;
                Ok(format!("best{i}"))
            })
            .collect::<Result<Vec<_>>>()?
            .join(", ");
        let mut init = String::new();
        let mut values = String::new();
        let mut update = String::new();
        for (i, key) in tuple.elems.iter().enumerate() {
            init.push_str(&format!("let best{i}: u64 = 0; "));
            values.push_str(&format!("let candidate{i}: u64 = {}; ", local.expr(key)?));
            update.push_str(&format!("best{i} = candidate{i}; "));
        }
        Ok(Some(format!(
            "{{ let matched = false; let ordinal: u64 = 0; {init}for element in {source} {{ let position = std.text.find_from({text}, {needle}, 0) ?? ({text}.len() + 1); if position <= {text}.len() {{ {values}if !matched || ({order}) {{ {update}matched = true }} }}; ordinal += 1 }}; if matched {{ .Some(({fields})) }} else {{ .None }} }}"
        )))
    }
    fn vector_source(&self, e: &Expr) -> Result<String> {
        if !self.infer(e).is_some_and(|ty| ty.starts_with("Vec<")) {
            return Err("expected borrowed vector".into());
        }
        self.arg(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn compile(src: &str) -> Result<String> {
        translate_types(&syn::parse_file(src).unwrap(), "example")
    }

    const SEARCH: &str = r#"
        struct Entry<T> { name: &'static str, id: T }
        struct Table<T> { rows: Vec<Entry<T>> }
        impl<T> Table<T> {
            fn choose(&self, text:&str) -> Option<(usize,usize)> {
                self.rows.iter().enumerate()
                    .filter_map(|(i,r)| text.find(r.name).map(|at|(i,at,r.name.len())))
                    .min_by(|(a,b,c),(d,e,f)| b.cmp(e).then_with(||f.cmp(c)).then_with(||a.cmp(d)))
                    .map(|(row,start,_width)|(start,row))
            }
            fn longest(&self)->usize {
                self.rows.iter().map(|r|r.name.len()).max().unwrap_or(0)
            }
        }
    "#;

    #[test]
    fn comparison_and_projection_follow_source_key_order() {
        let out = compile(SEARCH).unwrap();
        assert!(out.contains("candidate1 < best1 || (candidate1 == best1 && (candidate2 > best2"));
        assert!(out.contains("candidate0 < best0"));
        assert!(out.contains(".Some((best1, best0))"));
        assert!(out.contains("let mapped: u64 = element.name.len()"));
        let reversed = compile(&SEARCH.replace("f.cmp(c)", "c.cmp(f)")).unwrap();
        assert!(reversed.contains("candidate2 < best2"));
    }

    #[test]
    fn reject_unknown_or_effectful_orderings_and_nonzero_fallbacks() {
        for (a, b) in [
            ("f.cmp(c)", "f.cmp(b)"),
            ("||a.cmp(d)", "||{log(); a.cmp(d)}"),
            ("b.cmp(e)", "compare(b,e)"),
            ("unwrap_or(0)", "unwrap_or(1)"),
            ("(start,row)", "(start,unknown)"),
        ] {
            assert!(compile(&SEARCH.replace(a, b)).is_err(), "{b}");
        }
    }

    #[test]
    fn pass_mutable_record_to_generic_helper() {
        let src = r#"
        struct Buffer<T>{text:String, data:Vec<T>}
        struct Holder<T>{inner:Buffer<T>}
        impl<T> Buffer<T> {
            fn append(out:&mut Buffer<T>, s:&str){out.text.push_str(s);}
            fn forward(out:&mut Holder<T>,s:&str){Self::append(&mut out.inner,s);}
        }"#;
        let code = compile(src).unwrap();
        assert!(code.contains("Buffer.append(mut v_out.inner, v_s)"));
        assert!(compile(&src.replace("&mut out.inner,s);", "&out.inner,s);")).is_err());
    }
}
