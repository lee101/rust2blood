//! Lower the weak in-flight root store to a shared, non-persistent read.
use quote::ToTokens;
use syn::{Expr, Item, Stmt};

const REFERENCE: &str = include_str!("native_roots.rs.in");

fn variables(expr: &Expr, names: &mut Vec<String>) -> Result<(), String> {
    if let Expr::Binary(op) = expr
        && matches!(op.op, syn::BinOp::Or(_))
        && op.attrs.is_empty()
    {
        variables(&op.left, names)?;
        return variables(&op.right, names);
    }
    let bad = "unsupported certificate override check";
    let Expr::MethodCall(method) = expr else {
        return Err(bad.into());
    };
    let Expr::Call(call) = method.receiver.as_ref() else {
        return Err(bad.into());
    };
    let Some(Expr::Lit(lit)) = call.args.first() else {
        return Err(bad.into());
    };
    let syn::Lit::Str(key) = &lit.lit else {
        return Err(bad.into());
    };
    if expr.to_token_stream().to_string()
        != quote::quote!(std::env::var_os(#key).is_some()).to_string()
        || !matches!(key.value().as_str(), "SSL_CERT_DIR" | "SSL_CERT_FILE")
        || names.contains(&key.value())
    {
        return Err(bad.into());
    }
    names.push(key.value());
    Ok(())
}

fn extract(source: &str) -> Result<(Vec<String>, Vec<String>), String> {
    let file = syn::parse_file(source).map_err(|e| e.to_string())?;
    if file.attrs.iter().any(|a| !a.path().is_ident("doc")) {
        return Err("unexpected native root module attributes".into());
    }
    let mut names = vec![];
    let mut shape = vec![];
    for mut item in file.items {
        match &mut item {
            Item::Struct(s) if s.ident == "NativeRootsLoader" => {}
            Item::Impl(i) if matches!(&*i.self_ty,syn::Type::Path(p) if p.path.is_ident("NativeRootsLoader")) =>
                {}
            Item::Fn(f) if f.sig.ident == "load_roots" => {}
            Item::Fn(f) if f.sig.ident == "load" => {
                let Some(Stmt::Expr(Expr::If(branch), None)) = f.block.stmts.first_mut() else {
                    return Err("missing certificate overrides".into());
                };
                variables(&branch.cond, &mut names)?;
                *branch.cond = syn::parse_quote!(true);
            }
            _ => continue,
        }
        shape.push(item.into_token_stream().to_string());
    }
    Ok((shape, names))
}

pub fn translate(source: &str, ns: &str) -> Result<String, String> {
    let (shape, names) = extract(source)?;
    if shape != extract(REFERENCE)?.0 || names.len() != 2 {
        return Err("unsupported root loading or shared generation semantics".into());
    }
    let checks = names
        .iter()
        .map(|key| format!("std.sys.Env.var_bytes(\"{key}\") is .Some(_)"))
        .collect::<Vec<_>>()
        .join(" || ");
    Ok(include_str!("native_roots.blood")
        .replace("@NS@", ns)
        .replace("@OVERRIDES@", &checks))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_read_lifetime_and_override_presence() {
        let code = translate(REFERENCE, "trial").unwrap();
        assert!(code.contains("var_bytes(\"SSL_CERT_FILE\")"));
        let reversed = REFERENCE
            .replace("SSL_CERT_FILE", "TEMP")
            .replace("SSL_CERT_DIR", "SSL_CERT_FILE")
            .replace("TEMP", "SSL_CERT_DIR");
        let body = translate(&reversed, "trial").unwrap();
        assert!(body.find("SSL_CERT_DIR") < body.find("SSL_CERT_FILE"));
        for (a, b) in [
            ("is_none()", "is_some()"),
            ("var_os", "var"),
            (" || ", " && "),
            ("SSL_CERT_DIR", "SSL_CERT_FILE"),
            ("add_parsable_certificates", "add"),
            ("get_or_init", "get_or_try_init"),
            ("Arc::downgrade", "Arc::clone"),
        ] {
            let changed = REFERENCE.replace(a, b);
            assert_ne!(changed, REFERENCE);
            assert!(translate(&changed, "trial").is_err(), "{a}");
        }
    }
}
