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
}
