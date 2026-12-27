//! Checked decoding of byte buffer views. Keep the Rust error offset and
//! distinguish invalid sequences from a trailing, incomplete scalar.
use super::*;

pub(super) const RUNTIME: &str = include_str!("utf8.blood");

impl Scope {
    pub(super) fn utf8_match(&self, m: &syn::ExprMatch) -> Result<Option<String>> {
        let Expr::Call(call) = &*m.expr else {
            return Ok(None);
        };
        let Expr::Path(fun) = &*call.func else {
            return Ok(None);
        };
        if fun.qself.is_some()
            || fun.path.segments.len() != 3
            || !fun
                .path
                .segments
                .iter()
                .zip(["std", "str", "from_utf8"])
                .all(|(p, n)| p.ident == n && p.arguments.is_none())
        {
            return Ok(None);
        }
        if m.arms.len() != 2 || call.args.len() != 1 {
            return Err("expected complete UTF-8 match".into());
        }
        let Expr::Reference(r) = &call.args[0] else {
            return Err("expected borrowed byte buffer".into());
        };
        if r.mutability.is_some() {
            return Err("expected shared byte buffer".into());
        }
        let view = match &*r.expr {
            Expr::Index(index)
                if let Expr::Range(range) = &*index.index
                    && range.start.is_none()
                    && matches!(range.limits, syn::RangeLimits::HalfOpen(_))
                    && let Some(end) = &range.end
                    && self.infer(&index.expr) == Some("std.bytes.Bytes") =>
            {
                format!(
                    "{}.view_range(0, {})",
                    self.arg(&index.expr)?,
                    self.expr(end)?
                )
            }
            e if self.infer(e) == Some("std.bytes.Bytes") => format!("{}.view_of()", self.arg(e)?),
            _ => return Err("expected owned byte buffer or prefix".into()),
        };
        let mut seen = BTreeSet::new();
        let mut arms = Vec::new();
        for arm in &m.arms {
            let Pat::TupleStruct(p) = &arm.pat else {
                return Err("expected Result pattern".into());
            };
            let tag = p
                .path
                .get_ident()
                .ok_or("expected unqualified result")?
                .to_string();
            if !matches!(tag.as_str(), "Ok" | "Err")
                || !seen.insert(tag.clone())
                || p.elems.len() != 1
                || arm.guard.is_some()
            {
                return Err("expected unique Ok and Err".into());
            }
            let mut child = self.clone();
            let var = if matches!(p.elems[0], Pat::Wild(_)) {
                "_".into()
            } else {
                let key = name(&p.elems[0])?;
                child.local_types.insert(
                    key,
                    if tag == "Ok" { "str" } else { "RustUtf8Error" }.into(),
                );
                child.bind(&p.elems[0])?
            };
            let body = child.expr(&arm.body)?;
            let body = if body == "{\n\n}" {
                "{}".into()
            } else if body == var {
                format!("move {var}")
            } else {
                body.replace('\n', "\n    ")
            };
            arms.push(format!("    .{tag}({var}) => {body},"));
        }
        Ok(Some(format!(
            "match rust_from_utf8({view}) {{\n{}\n}}",
            arms.join("\n")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checked_buffer_match() {
        let src = "struct Decoder {buf:Vec<u8>} impl Decoder {fn check(&mut self,chunk:&[u8])->usize {self.buf.extend_from_slice(chunk); match std::str::from_utf8(&self.buf){Ok(text)=>text.len(),Err(err)=>err.valid_up_to()}}}";
        let translate = |s: &str| translate_types(&syn::parse_file(s).unwrap(), "example");
        let code = translate(src).unwrap();
        assert!(code.contains("match rust_from_utf8(v_self.buf.view_of())"));
        assert!(code.contains(".push_bytes(v_chunk)"));
        for bad in [
            "Ok(err)=>0",
            "Err(err) if true=>0",
            "Err(err)=>err.unsupported()",
            "_=>0",
        ] {
            assert!(
                translate(&src.replace("Err(err)=>err.valid_up_to()", bad)).is_err(),
                "{bad}"
            );
        }
    }
}
