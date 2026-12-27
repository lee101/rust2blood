use super::*;

impl Scope {
    // A returned binding pins otherwise ambiguous generic default arguments.
    pub(super) fn return_default(&mut self, l: &syn::Local, e: &Expr) -> Result<Option<String>> {
        if let Some((local, ty)) = &self.returned_local
            && let Pat::Ident(id) = &l.pat
            && id.ident == local
            && l.init.as_ref().is_some_and(|i| i.diverge.is_none())
            && let Expr::Call(c) = e
            && c.args.is_empty()
            && let Expr::Path(p) = &*c.func
            && p.qself.is_none()
            && p.path.leading_colon.is_none()
            && p.path.segments.len() == 2
            && p.path.segments.iter().all(|s| s.arguments.is_none())
            && p.path.segments[1].ident == "default"
            && let Some((base, args)) = ty.strip_suffix('>').and_then(|t| t.split_once('<'))
            && p.path.segments[0].ident == base
            && self.defaults.contains(base)
        {
            let call = format!("{base}.default<{args}>()");
            self.local_types.insert(local.clone(), ty.clone());
            return Ok(Some(format!("let {} = {call}", self.bind(&l.pat)?)));
        }
        Ok(None)
    }

    pub(super) fn option_branch(&self, cond: &syn::ExprLet, body: &Block) -> Result<String> {
        let Pat::TupleStruct(p) = &*cond.pat else {
            return Err("expected Some".into());
        };
        if !p.path.is_ident("Some")
            && let Expr::Reference(r) = &*cond.expr
            && r.mutability.is_none()
            && matches!(&*r.expr, Expr::Path(_))
        {
            let mut child = self.clone();
            let (_, _, key) = child.payload_pattern(&cond.pat, self.infer(&r.expr))?;
            return Ok(format!(
                "if {} is {key} {}",
                self.arg(&r.expr)?,
                child.statements(body)?
            ));
        }
        if !p.path.is_ident("Some") || p.elems.len() != 1 {
            return Err("expected one Some binding".into());
        }
        let mut child = self.clone();
        let binding = child.bind(&p.elems[0])?;
        child.mark_taken(&cond.pat, &cond.expr);
        if let Expr::MethodCall(m) = &*cond.expr
            && m.turbofish.is_none()
        {
            if m.method == "find"
                && m.args.len() == 1
                && self.infer(&m.receiver) == Some("str")
                && matches!(&*m.receiver, Expr::Path(_))
            {
                let text = self.arg(&m.receiver)?;
                let needle = self.arg(&m.args[0])?;
                return Ok(format!(
                    "{{ let {binding} = std.text.find_from({text}, {needle}, 0) ?? ({text}.len()+1); if {binding} <= {text}.len() {} }}",
                    child.statements(body)?
                ));
            }
            if m.method == "map"
                && m.args.len() == 1
                && let Expr::MethodCall(r) = &*m.receiver
                && r.method == "as_ref"
                && r.args.is_empty()
                && r.turbofish.is_none()
                && self
                    .infer(&r.receiver)
                    .is_some_and(|s| s.starts_with("Option<"))
                && let Expr::Closure(cl) = &m.args[0]
                && cl.inputs.len() == 1
                && cl.asyncness.is_none()
                && let Expr::Field(field) = &*cl.body
                && let syn::Member::Named(member) = &field.member
                && matches!(&*field.base,Expr::Path(k) if k.path.is_ident(name(&cl.inputs[0])?.as_str()))
            {
                let source = self.arg(&r.receiver)?;
                return Ok(format!(
                    "if {source} is .Some(mapped) {{ let {binding} = mapped.{member}.clone(); {} }}",
                    child.statements(body)?
                ));
            }
            if m.method == "as_mut"
                && m.args.is_empty()
                && self
                    .infer(&m.receiver)
                    .is_some_and(|s| s.starts_with("Option<"))
            {
                let source = self.arg(&m.receiver)?;
                let var = name(&p.elems[0])?;
                let [Stmt::Expr(Expr::MethodCall(push), Some(_))] = &body.stmts[..] else {
                    return Err("expected single optional mutation".into());
                };
                if push.method != "push_str"
                    || push.args.len() != 1
                    || push.turbofish.is_some()
                    || !matches!(
                        &push.args[0],
                        Expr::Reference(_) | Expr::Path(_) | Expr::Lit(_)
                    )
                    || !matches!(&*push.receiver,Expr::Field(f) if matches!(&*f.base,Expr::Path(x) if x.path.is_ident(var.as_str())))
                {
                    return Err("expected optional string append".into());
                }
                return Ok(format!(
                    "if std.mem.take(mut {source}) is .Some({binding}) {{ {}; {source} = .Some(move {binding}) }}",
                    child.expr(&Expr::MethodCall(push.clone()))?
                ));
            }
        }
        let rhs = self.expr(&cond.expr)?;
        Ok(format!(
            "if {rhs} is .Some({binding}) {}",
            child.statements(body)?
        ))
    }
}

impl Scope {
    pub(super) fn mark_taken(&mut self, pattern: &Pat, source: &Expr) {
        if let Pat::TupleStruct(p) = pattern
            && p.path.is_ident("Some")
            && let Some(Pat::Ident(var)) = p.elems.first()
            && let Expr::MethodCall(call) = source
            && call.method == "take"
            && self
                .infer(&call.receiver)
                .is_some_and(|s| s.starts_with("Option<"))
        {
            self.taken_records.insert(var.ident.to_string());
        }
    }
}

#[derive(Default)]
pub(super) struct StorageRequirements {
    pub(super) fields: BTreeSet<String>,
}
impl<'a> syn::visit::Visit<'a> for StorageRequirements {
    fn visit_expr_method_call(&mut self, call: &'a syn::ExprMethodCall) {
        if (call.method == "take" || call.method == "as_mut")
            && call.args.is_empty()
            && let Expr::Field(f) = &*call.receiver
            && let syn::Member::Named(field) = &f.member
            && matches!(&*f.base,Expr::Path(p) if p.path.is_ident("self"))
        {
            self.fields.insert(field.to_string());
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

impl Scope {
    pub(super) fn take_place(c: &syn::ExprCall) -> Option<&Expr> {
        let Expr::Path(p) = &*c.func else { return None };
        if p.qself.is_some()
            || p.path.leading_colon.is_some()
            || c.args.len() != 1
            || p.path.segments.len() != 3
            || !p
                .path
                .segments
                .iter()
                .zip(["std", "mem", "take"])
                .all(|(s, n)| s.ident == n && s.arguments.is_none())
        {
            return None;
        }
        let Expr::Reference(r) = &c.args[0] else {
            return None;
        };
        (r.mutability.is_some() && matches!(&*r.expr, Expr::Path(_) | Expr::Field(_)))
            .then_some(&r.expr)
    }

    pub(super) fn call_arg(&self, x: &Expr) -> Result<String> {
        let value = self.arg(x)?;
        if matches!(x,Expr::Path(p) if p.path.get_ident().is_some_and(|v|self.mutable_inputs.contains(&v.to_string())))
        {
            return Ok(format!("mut {value}"));
        }
        Ok(value)
    }

    pub(super) fn conditional_binding(&self, i: &syn::ExprIf) -> Result<Option<String>> {
        let (cond, guard) = match &*i.cond {
            Expr::Binary(b)
                if matches!(b.op, BinOp::And(_))
                    && let Expr::Let(l) = &*b.left =>
            {
                (l, Some(&*b.right))
            }
            Expr::Let(l) => (l, None),
            _ => return Ok(None),
        };
        let Pat::TupleStruct(p) = &*cond.pat else {
            return Ok(None);
        };
        if !p.path.is_ident("Some") || p.elems.len() != 1 {
            return Ok(None);
        }
        if let Expr::MethodCall(m) = &*cond.expr
            && m.method == "last_mut"
            && i.else_branch.is_none()
        {
            return self
                .merge_tail(&p.elems[0], m, guard, &i.then_branch)
                .map(Some);
        }
        if guard.is_none()
            && (i.else_branch.is_none()
                || matches!(&*cond.expr,Expr::MethodCall(m) if m.method=="last_mut"))
        {
            return Ok(None);
        }
        let mut child = self.clone();
        let pat = child.bind(&p.elems[0])?;
        let mut source = self.arg(&cond.expr)?;
        if matches!(&*cond.expr, Expr::Field(_))
            && self
                .infer(&cond.expr)
                .is_some_and(|s| s.starts_with("Option<"))
        {
            source.push_str(".clone()");
        }
        let body = child.statements(&i.then_branch)?;
        let other = if let Some((_, e)) = &i.else_branch {
            format!(" else {}", self.expr(e)?)
        } else {
            String::new()
        };
        let check = if let Some(g) = guard {
            format!(" && {}", child.expr(g)?)
        } else {
            String::new()
        };
        Ok(Some(format!(
            "if {source} is .Some({pat}){check} {body}{other}"
        )))
    }
}

impl Scope {
    // Rust can mutate a tuple payload through last_mut. Blood exposes a view
    // at an index, so check the variant before moving the final value out.
    fn merge_tail(
        &self,
        pattern: &Pat,
        call: &syn::ExprMethodCall,
        guard: Option<&Expr>,
        body: &Block,
    ) -> Result<String> {
        let Pat::TupleStruct(case) = pattern else {
            return Err("expected tail variant".into());
        };
        let (owner, variant) = self.variant(&case.path)?;
        let seq = self.arg(&call.receiver)?;
        let vector = self
            .infer(&call.receiver)
            .and_then(|t| t.strip_prefix("Vec<")?.strip_suffix('>'))
            .ok_or("expected vector")?;
        if !matches!(&*call.receiver, Expr::Path(_))
            || !call.args.is_empty()
            || call.turbofish.is_some()
            || vector.split('<').next() != Some(&owner)
        {
            return Err("unsupported last_mut target".into());
        }
        let fields = self
            .payloads
            .get(&(owner, variant.clone()))
            .ok_or("missing tail payload")?;
        if fields.len() != case.elems.len() || fields.last().is_none_or(|(_, ty)| ty != "str") {
            return Err("expected final string field".into());
        }
        let [
            Stmt::Expr(Expr::MethodCall(push), Some(_)),
            Stmt::Expr(Expr::Return(ret), _),
        ] = &body.stmts[..]
        else {
            return Err("expected tail append and return".into());
        };
        let last = name(case.elems.last().unwrap())?;
        if ret.expr.is_some()
            || push.method != "push_str"
            || push.args.len() != 1
            || push.turbofish.is_some()
            || !matches!(&*push.receiver,Expr::Path(p) if p.path.is_ident(last.as_str()))
        {
            return Err("expected tail string append".into());
        }
        let value = self.arg(&push.args[0])?;
        let (condition, bind, restore) = match (fields.len(), guard) {
            (1, None) => (
                format!("if {seq}[{seq}.len()-1] is .V{variant}(_) {{ merge = true }}"),
                "tail_text",
                "move tail_text",
            ),
            (2, Some(Expr::Binary(b)))
                if matches!(b.op, BinOp::Eq(_))
                    && let Expr::Unary(u) = &*b.left
                    && matches!(u.op, syn::UnOp::Deref(_))
                    && matches!(&*u.expr, Expr::Path(p) if p.path.is_ident(name(&case.elems[0])?.as_str()))
                    && matches!(&*b.right, Expr::Path(_)) =>
            {
                let key = self.arg(&b.right)?;
                (
                    format!(
                        "if {seq}[{seq}.len()-1] is .V{variant}(tail_key, _) {{ if tail_key == {key} {{ merge = true }} }}"
                    ),
                    "saved_key, tail_text",
                    "move saved_key, move tail_text",
                )
            }
            _ => return Err("expected optional tag equality".into()),
        };
        Ok(format!(
            "if !{seq}.is_empty() {{\n    let merge = false\n    {condition}\n    if merge {{\n        let previous = {seq}.pop() catch {{ std.NotFound {{ .. }} => {{ assert false; return }} }}\n        if previous is .V{variant}({bind}) {{\n            tail_text.push({value})\n            {seq}.push(.V{variant}({restore}))\n            return\n        }}\n        assert false\n    }}\n}}"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn translate(src: &str) -> Result<String> {
        translate_types(&syn::parse_file(src).unwrap(), "example")
    }
    const STREAM: &str = r#"
        struct Output<T>{parts:Vec<T>}
        impl<T> Default for Output<T>{fn default()->Self{Self{parts:Vec::new()}}}
        struct Piece<T>{key:T, text:String}
        struct Reader<T>{buffer:String, current:Option<Piece<T>>}
        trait Read {type Item; fn read(&mut self)->Output<Self::Item>;}
        impl<T> Read for Reader<T> {
            type Item=Piece<T>;
            fn read(&mut self)->Output<Self::Item>{
                let mut result=Output::default();
                let mut used=0;
                loop {
                    let remaining=&self.buffer[used..];
                    if let Some(at)=remaining.find("猫"){
                        if let Some(part)=self.current.as_mut(){
                            part.text.push_str(&remaining[..at]);
                        }
                        used+=at+3;
                        continue;
                    }
                    break;
                }
                self.buffer.drain(..used);
                if let Some(part)=self.current.take(){
                    result.parts.push(Piece{key:part.key,text:part.text});
                }
                result
            }
        }
    "#;
    #[test]
    fn defaulted_associated_output_and_owned_option_fields() {
        let code = translate(STREAM).unwrap();
        for marker in [
            "impl<T: std.Storable>",
            "Output.default<Piece<T>>()",
            "std.text.find_from(v_remaining",
            "v_self.current = .Some(move v_part)",
            "key: move v_part.key",
            "if offset > 0",
        ] {
            assert!(code.contains(marker), "{marker}: {code}");
        }
    }

    #[test]
    fn refuse_missing_default_and_early_exit_during_mutation() {
        for (from, to) in [
            ("Output::default()", "Other::default()"),
            ("part.text.push_str(&remaining[..at]);", "return result;"),
            ("drain(..used)", "drain(1..used)"),
        ] {
            assert!(translate(&STREAM.replace(from, to)).is_err(), "{to}");
        }
    }

    #[test]
    fn project_first_match_without_copying_the_search_key() {
        let input = r#"
        struct Row<T>{key:&'static str, value:T}
        struct Table<T>{rows:Vec<Row<T>>}
        impl<T:Copy> Table<T>{
            fn find(&self,s:&str)->Option<T>{
                self.rows.iter().find(|row|row.key==s).map(|found|found.value)
            }
            fn prefix(&self,s:&str)->bool{
                let s=s.trim_end();
                self.rows.iter().any(|r| r.key.starts_with(s))
            }
        }"#;
        let code = translate(input).unwrap();
        assert!(code.contains("element.key == v_s)"));
        assert!(code.contains("break .Some(element.value.clone())"));
        assert!(code.contains("element.key.starts_with(trimmed_s)"));
        assert!(translate(&input.replace("found.value", "other.value")).is_err());
    }

    #[test]
    fn guard_tail_append() {
        let src = "enum Part<T>{Text(String),Delta(T,String)} fn merge<T:Copy+Eq>(parts:&mut Vec<Part<T>>,key:T,s:String){ if let Some(Part::Delta(old,text))=parts.last_mut() && *old==key { text.push_str(&s);return; } }";
        let code = translate(src).unwrap();
        assert!(code.contains("v_parts.pop()"));
        for bad in ["*old!=key", "*other==key"] {
            assert!(translate(&src.replace("*old==key", bad)).is_err());
        }
        assert!(translate(&src.replace("return;", "")).is_err());
    }
}
