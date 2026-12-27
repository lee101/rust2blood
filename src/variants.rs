//! Data-carrying enum declarations and match bindings.
use super::*;
use syn::{Fields, Member};

impl Scope {
    pub(super) fn payload_pattern(
        &mut self,
        pat: &Pat,
        subject: Option<&str>,
    ) -> Result<(String, String, String)> {
        let path = match pat {
            Pat::Struct(p) if p.qself.is_none() => &p.path,
            Pat::TupleStruct(p) if p.qself.is_none() => &p.path,
            _ => return Err("unsupported enum pattern".into()),
        };
        let (owner, variant) = self.variant(path)?;
        let fields = self
            .payloads
            .get(&(owner.clone(), variant.clone()))
            .ok_or("expected payload")?
            .clone();
        let mut keys = BTreeSet::new();
        let mut parts = Vec::new();
        let mut bind = |key: &str, p: &Pat| -> Result<String> {
            let ty = fields
                .iter()
                .find(|(name, _)| name == key)
                .ok_or("unknown enum field")?
                .1
                .clone();
            if !keys.insert(key.to_string()) {
                return Err("duplicate enum field".into());
            }
            if matches!(p, Pat::Wild(_)) {
                return Ok("_".into());
            }
            if let Pat::Path(path) = p
                && path.qself.is_none()
            {
                let (enum_name, unit) = self.variant(&path.path)?;
                if self.variants[&enum_name].len() != 1
                    || self
                        .payloads
                        .contains_key(&(enum_name.clone(), unit.clone()))
                {
                    return Err("nested enum pattern must be irrefutable".into());
                }
                // A one-variant tag has no other possible value. Verify its
                // concrete type before erasing the nested pattern.
                let resolved = if let Some(params) = self.enum_params.get(&owner)
                    && let Some(index) = params.iter().position(|p| p == &ty)
                {
                    let Some(args) = subject
                        .and_then(|s| s.strip_prefix(&owner))
                        .and_then(|s| s.strip_prefix('<')?.strip_suffix('>'))
                    else {
                        return Err("unknown generic match subject".into());
                    };
                    if args.contains(['<', '>']) || args.split(',').count() != params.len() {
                        return Err("unsupported nested type argument".into());
                    }
                    args.split(',').nth(index).unwrap().trim()
                } else {
                    &ty
                };
                if resolved != enum_name {
                    return Err("nested variant does not match payload type".into());
                }
                return Ok("_".into());
            }
            let id = name(p)?;
            let binding = self.bind(p)?;
            if ty == "str" {
                self.borrowed_strings.insert(id.clone());
            }
            self.local_types.insert(id, ty);
            Ok(binding)
        };
        let pattern = match pat {
            Pat::Struct(p) => {
                for field in &p.fields {
                    let Member::Named(id) = &field.member else {
                        return Err("numbered struct field".into());
                    };
                    let binding = bind(&id.to_string(), &field.pat)?;
                    parts.push(format!("f_{id}: {binding}"));
                }
                if p.rest.is_some() {
                    parts.push("..".into())
                } else if parts.len() != fields.len() {
                    return Err("incomplete enum pattern".into());
                }
                format!(".V{variant} {{ {} }}", parts.join(", "))
            }
            Pat::TupleStruct(p) if p.elems.len() == fields.len() => {
                for (n, pat) in p.elems.iter().enumerate() {
                    parts.push(bind(&n.to_string(), pat)?)
                }
                format!(".V{variant}({})", parts.join(", "))
            }
            _ => return Err("unsupported tuple pattern".into()),
        };
        Ok((owner, variant, pattern))
    }
    pub(super) fn register_payloads(&mut self, e: &syn::ItemEnum) -> Result<String> {
        let mut variants = vec![];
        let mut unit = true;
        for v in &e.variants {
            let tag = format!("V{}", v.ident);
            if matches!(v.fields, Fields::Unit) {
                variants.push(tag);
                continue;
            }
            if v.fields.is_empty() {
                return Err("empty payload".into());
            }
            unit = false;
            let mut fields = Vec::new();
            let mut decls = vec![];
            for (i, f) in v.fields.iter().enumerate() {
                let ty = module::module_type(&f.ty, &self.types, None)?;
                if let Some(id) = &f.ident {
                    decls.push(format!("f_{id}: {ty}"));
                    fields.push((id.to_string(), ty));
                } else {
                    decls.push(ty.clone());
                    fields.push((i.to_string(), ty));
                }
            }
            self.payloads
                .insert((e.ident.to_string(), v.ident.to_string()), fields);
            let parts = decls.join(", ");
            variants.push(if matches!(v.fields, Fields::Named(_)) {
                format!("{tag} {{ {parts} }}")
            } else {
                format!("{tag}({parts})")
            });
        }
        let derive = if unit {
            "@derive(Copy, std.Eq, std.Ord)\n"
        } else {
            ""
        };
        Ok(format!(
            "{derive}pub enum {} {{ {}, }}",
            e.ident,
            variants.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tuple_and_named_bindings() {
        let out = translate_module(
            &syn::parse_file(
                r#"
            enum Id { Remote { key:String }, Local(String) }
            fn remote(key:String)->Id { Id::Remote { key } }
            fn local(key:String)->Id { Id::Local(key) }
            fn name(id:Id)->String {
                match id {Id::Remote { key }=>key, Id::Local(text)=>text}
            }
        "#,
            )
            .unwrap(),
            "demo",
        )
        .unwrap();
        assert!(out.contains("Id.VLocal(v_key.clone())"));
        assert!(out.contains("Id.VRemote { f_key: v_key.clone() }"));
        assert!(out.contains(".VLocal(v_text) => v_text.clone()"));
    }
    #[test]
    fn reject_missing_or_unknown_fields() {
        for expr in [
            "Id::Remote {}",
            "Id::Remote { wrong:key }",
            "Id::Remote(key)",
            "Id::Remote",
        ] {
            let src =
                format!("enum Id {{Remote {{key:String}}}} fn bad(key:String)->Id {{{expr}}}");
            assert!(
                translate_module(&syn::parse_file(&src).unwrap(), "demo").is_err(),
                "{expr}"
            );
        }
    }
}
