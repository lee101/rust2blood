//! Project request header resolution and the constant environment mappings
//! supplied by a provider constructor. Keep credentials out of generated code.
use quote::{ToTokens, quote};
use std::collections::{BTreeMap, BTreeSet};
use syn::{Expr, File, Item, Stmt, Type};
type R<T> = Result<T, String>;

pub(crate) fn method<'a>(file: &'a File, owner: &str, name: &str) -> R<&'a syn::ImplItemFn> {
    let mut candidates = file
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Impl(b)
                if b.trait_.is_none()
                    && matches!(&*b.self_ty,Type::Path(t) if t.path.is_ident(owner)) =>
            {
                Some(b)
            }
            _ => None,
        })
        .flat_map(|b| {
            b.items.iter().filter_map(move |item| match item {
                syn::ImplItem::Fn(f) if f.sig.ident == name => Some((b, f)),
                _ => None,
            })
        });
    let (b, f) = candidates.next().ok_or("missing header method")?;
    if candidates.next().is_some()
        || b.unsafety.is_some()
        || !b.generics.params.is_empty()
        || b.generics.where_clause.is_some()
        || !file
            .attrs
            .iter()
            .chain(&b.attrs)
            .chain(&f.attrs)
            .all(|a| a.path().is_ident("doc"))
    {
        return Err("ambiguous or conditional header method".into());
    }
    Ok(f)
}

fn check_resolver(f: &syn::ImplItemFn) -> R<()> {
    let expected = quote! {{
        let __capacity = self.http_headers.as_ref().map_or(0, HashMap::len)
            + self.env_http_headers.as_ref().map_or(0, HashMap::len);
        let mut __headers = HeaderMap::with_capacity(__capacity);
        if let Some(__extra) = &self.http_headers {
            for (__k, __v) in __extra {
                if let (Ok(__name), Ok(__value)) = (
                    HeaderName::try_from(__k),
                    HeaderValue::try_from(__v.as_str())
                ) {
                    __headers.insert(__name, __value);
                }
            }
        }
        if let Some(__env_headers) = &self.env_http_headers {
            for (__header, __env_var) in __env_headers {
                if let Ok(__val) = std::env::var(__env_var)
                    && !__val.trim().is_empty()
                    && let (Ok(__name), Ok(__value)) =
                        (HeaderName::try_from(__header), HeaderValue::try_from(__val))
                {
                    __headers.insert(__name, __value);
                }
            }
        }
        Ok(__headers)
    }};
    if f.sig.to_token_stream().to_string()
        != quote!(fn build_header_map(&self)->CodexResult<HeaderMap>).to_string()
        || !crate::pattern::fits(expected, f.block.to_token_stream(), &mut BTreeMap::new())
    {
        return Err("unsupported header resolution".into());
    }
    Ok(())
}

fn pairs(expr: &Expr) -> R<Vec<(String, String)>> {
    let fail = "expected literal environment header pairs";
    let Expr::Call(some) = expr else {
        return Err(fail.into());
    };
    let Some(Expr::MethodCall(collect)) = some.args.first() else {
        return Err(fail.into());
    };
    let Expr::MethodCall(iter) = &*collect.receiver else {
        return Err(fail.into());
    };
    let Expr::Array(array) = &*iter.receiver else {
        return Err(fail.into());
    };
    let expected = quote!(Some(#array.into_iter().collect(),));
    if expr.to_token_stream().to_string() != expected.to_string()
        && expr.to_token_stream().to_string()
            != quote!(Some(#array.into_iter().collect())).to_string()
    {
        return Err(fail.into());
    }
    let mut result = vec![];
    for elem in &array.elems {
        let Expr::Tuple(pair) = elem else {
            return Err(fail.into());
        };
        let Some(Expr::MethodCall(k)) = pair.elems.first() else {
            return Err(fail.into());
        };
        let Some(Expr::MethodCall(v)) = pair.elems.last() else {
            return Err(fail.into());
        };
        let Expr::Path(p) = &*k.receiver else {
            return Err(fail.into());
        };
        let id = p.path.get_ident().ok_or(fail)?;
        let Expr::Lit(l) = &*v.receiver else {
            return Err(fail.into());
        };
        let syn::Lit::Str(var) = &l.lit else {
            return Err(fail.into());
        };
        let env = var.value();
        if !crate::ident(&env)
            || !crate::ident(&id.to_string())
            || ![
                quote!((#id.to_string(),#var.to_string(),)),
                quote!((#id.to_string(),#var.to_string())),
            ]
            .iter()
            .any(|s| s.to_string() == elem.to_token_stream().to_string())
        {
            return Err(fail.into());
        }
        result.push((id.to_string(), env));
    }
    if result.is_empty() {
        return Err(fail.into());
    }
    Ok(result)
}

pub fn translate(
    file: &File,
    constants: &File,
    ns: &str,
    owner: &str,
    constructor: &str,
) -> R<String> {
    let mut records = file.items.iter().filter_map(|item| match item {
        Item::Struct(s) if s.ident == owner => Some(s),
        _ => None,
    });
    let record = records.next().ok_or("missing provider record")?;
    if records.next().is_some()
        || record
            .attrs
            .iter()
            .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
    {
        return Err("conditional or ambiguous provider record".into());
    }
    for (name, shape) in [
        (
            "http_headers",
            quote!(Option<HashMap<String, RedactedString>>),
        ),
        ("env_http_headers", quote!(Option<HashMap<String, String>>)),
    ] {
        let mut fields = record
            .fields
            .iter()
            .filter(|f| f.ident.as_ref().is_some_and(|n| n == name));
        let field = fields.next().ok_or("missing provider map")?;
        if fields.next().is_some()
            || field
                .attrs
                .iter()
                .any(|a| !a.path().is_ident("doc") && !a.path().is_ident("serde"))
            || field.ty.to_token_stream().to_string()
                != syn::parse2::<Type>(shape)
                    .map_err(|e| e.to_string())?
                    .to_token_stream()
                    .to_string()
        {
            return Err("unsupported provider header field".into());
        }
    }
    let f = method(file, owner, "build_header_map")?;
    check_resolver(f)?;
    let ctor = method(file, owner, constructor)?;
    let [Stmt::Expr(Expr::Struct(record), None)] = ctor.block.stmts.as_slice() else {
        return Err("expected record constructor".into());
    };
    if !record.path.is_ident(owner) || record.rest.is_some() || !record.attrs.is_empty() {
        return Err("unexpected constructor".into());
    }
    let mut fields = record
        .fields
        .iter()
        .filter(|x| matches!(&x.member,syn::Member::Named(id) if id=="env_http_headers"));
    let mapping = fields.next().ok_or("missing env_http_headers")?;
    if fields.next().is_some()
        || !mapping.attrs.is_empty()
        || !constants.attrs.iter().all(|a| a.path().is_ident("doc"))
    {
        return Err("conditional environment headers".into());
    }
    let mut keys = BTreeSet::new();
    let mut rows = String::new();
    for (name, env) in pairs(&mapping.expr)? {
        let mut candidates = constants.items.iter().filter_map(|item| match item {
            Item::Const(c) if c.ident == name => Some(c),
            _ => None,
        });
        let c = candidates.next().ok_or("missing header name")?;
        if candidates.next().is_some()
            || !c.attrs.iter().all(|a| a.path().is_ident("doc"))
            || c.ty.to_token_stream().to_string() != quote!(&str).to_string()
            || !matches!(c.vis, syn::Visibility::Public(_))
        {
            return Err("ambiguous header name".into());
        }
        let Expr::Lit(l) = &*c.expr else {
            return Err("expected header literal".into());
        };
        let syn::Lit::Str(s) = &l.lit else {
            return Err("expected header string".into());
        };
        let key = s.value();
        if key.is_empty()
            || key.len() > 65535
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !keys.insert(key.clone())
        {
            return Err("unsupported or duplicate default header".into());
        }
        rows += &format!("    result.insert({key:?}, {env:?})\n");
    }
    Ok(format!(
        "namespace {ns}\n\npub fn {constructor}_env_http_headers() -> Map<str, str> {{\n    let result = Map.new<str, str>()\n{rows}    move result\n}}\n\n{}",
        include_str!("headers.blood")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn env_bindings_must_be_literal_and_unconditional() {
        let src = r#"Some([(HDR.to_string(),"EXAMPLE".to_string(),),].into_iter().collect(),)"#;
        let lower = |s: &str| pairs(&syn::parse_str(s).unwrap());
        assert_eq!(lower(src).unwrap(), [("HDR".into(), "EXAMPLE".into())]);
        for (from, to) in [
            ("EXAMPLE", "X-Test: injected"),
            ("HDR", "dynamic()"),
            ("collect", "count"),
            ("HDR.to_string()", "HDR.clone()"),
            ("Some", "other"),
            ("EXAMPLE", ""),
            ("EXAMPLE", "VARIABLE=default"),
        ] {
            assert!(lower(&src.replace(from, to)).is_err(), "{to}");
        }
    }

    #[test]
    fn resolver_preserves_order_and_validation() {
        let src = r#"fn build_header_map(&self)->CodexResult<HeaderMap>{
            let n=self.http_headers.as_ref().map_or(0,HashMap::len)+self.env_http_headers.as_ref().map_or(0,HashMap::len);
            let mut h=HeaderMap::with_capacity(n);
            if let Some(map)=&self.http_headers {
                for (k,v) in map {
                    if let (Ok(name),Ok(value))=(HeaderName::try_from(k),HeaderValue::try_from(v.as_str())){
                        h.insert(name,value);
                    }
                }
            }
            if let Some(vars)=&self.env_http_headers{
                for (header,var) in vars{
                    if let Ok(val)=std::env::var(var) && !val.trim().is_empty() && let (Ok(name),Ok(value))=(HeaderName::try_from(header),HeaderValue::try_from(val)){
                        h.insert(name,value);
                    }
                }
            }
            Ok(h)
        }"#;
        let check = |s: &str| check_resolver(&syn::parse_str(s).unwrap());
        check(src).unwrap();
        for (from, to) in [
            ("!val.", "val."),
            ("var(var)", "var(header)"),
            ("h.insert", "h.append"),
            ("v.as_str()", "val"),
            ("Ok(h)", "Ok(other)"),
            ("self.env_http_headers", "self.other"),
        ] {
            assert!(check(&src.replace(from, to)).is_err(), "{to}");
        }
    }
}
