//! Compile the proxy fallback chains and bounded decision cache. Resolver I/O
//! and URI parsing stay with the transport. Only recognized control flow is safe.
use quote::ToTokens;
use std::{fs, path::Path};
use syn::{Expr, Item, Lit, Stmt};

const SOURCE: &str = include_str!("proxy.rs.in");

fn chain(e: &Expr, keys: &mut Vec<String>) -> Result<(), String> {
    let bad = "unsupported proxy fallback";
    match e {
        Expr::Block(b) if b.attrs.is_empty() && b.label.is_none() => {
            let [Stmt::Expr(inner, None)] = b.block.stmts.as_slice() else {
                return Err(bad.into());
            };
            chain(inner, keys)
        }
        Expr::MethodCall(m)
            if m.method == "or_else"
                && m.attrs.is_empty()
                && m.turbofish.is_none()
                && m.args.len() == 1 =>
        {
            let Expr::Closure(c) = &m.args[0] else {
                return Err(bad.into());
            };
            let body = &c.body;
            let expected: syn::ExprClosure = syn::parse_quote!(|| #body);
            if c.to_token_stream().to_string() != expected.to_token_stream().to_string() {
                return Err(bad.into());
            }
            chain(&m.receiver, keys)?;
            chain(body, keys)
        }
        Expr::Call(c) if c.args.len() == 2 => {
            let Expr::Lit(l) = &c.args[1] else {
                return Err(bad.into());
            };
            let Lit::Str(key) = &l.lit else {
                return Err(bad.into());
            };
            if !matches!(
                key.value().as_str(),
                "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY"
            ) || c.to_token_stream().to_string()
                != quote::quote!(proxy_env_value(env,#key)).to_string()
            {
                return Err(bad.into());
            }
            keys.push(key.value());
            Ok(())
        }
        _ => Err(bad.into()),
    }
}

#[derive(Default)]
struct Plan {
    limits: Vec<u64>,
    keys: Vec<Vec<String>>,
}

fn extract(text: &str) -> Result<(String, Plan), String> {
    let mut f = syn::parse_file(text).map_err(|e| e.to_string())?;
    f.attrs.retain(|a| !a.path().is_ident("doc"));
    f.items.retain(|item| match item {
        Item::Const(c) => matches!(
            c.ident.to_string().as_str(),
            "SYSTEM_PROXY_SUCCESS_CACHE_TTL"
                | "SYSTEM_PROXY_UNAVAILABLE_CACHE_TTL"
                | "SYSTEM_PROXY_CACHE_MAX_ENTRIES"
        ),
        Item::Impl(i) => {
            matches!(i.self_ty.as_ref(),syn::Type::Path(p) if p.path.is_ident("EnvProxyKind"))
        }
        Item::Enum(e) => e.ident == "EnvProxyKind",
        Item::Struct(s) => s.ident == "CachedSystemProxyDecision",
        Item::Fn(fun) => matches!(
            fun.sig.ident.to_string().as_str(),
            "route_from_system_decision"
                | "resolve_env_proxy_route"
                | "proxy_resolution_url"
                | "cached_system_proxy_decision_from_cache"
                | "insert_system_proxy_cache_entry"
                | "system_proxy_cache_key"
                | "proxy_env_value"
        ),
        _ => false,
    });
    let mut plan = Plan::default();
    for item in &mut f.items {
        match item {
            Item::Const(c) => {
                let expr = match c.expr.as_mut() {
                    Expr::Call(call) if call.args.len() == 1 => &mut call.args[0],
                    e => e,
                };
                let Expr::Lit(l) = expr else {
                    return Err("expected constant proxy limit".into());
                };
                let Lit::Int(n) = &l.lit else {
                    return Err("expected integer proxy limit".into());
                };
                let value = n.base10_parse::<u64>().map_err(|e| e.to_string())?;
                if !n.suffix().is_empty() || !(1..=4096).contains(&value) {
                    return Err("unsupported proxy limit".into());
                }
                plan.limits.push(value);
                l.lit = syn::parse_quote!(1);
            }
            Item::Fn(fun) if fun.sig.ident == "resolve_env_proxy_route" => {
                let Some(Stmt::Local(local)) = fun.block.stmts.first_mut() else {
                    return Err("expected proxy binding".into());
                };
                let Some(Expr::Match(m)) = local.init.as_mut().map(|i| i.expr.as_mut()) else {
                    return Err("expected proxy selection".into());
                };
                for arm in &mut m.arms {
                    let mut keys = Vec::new();
                    chain(&arm.body, &mut keys)?;
                    plan.keys.push(keys);
                    *arm.body = syn::parse_quote!(None);
                    arm.comma = Some(Default::default());
                }
            }
            _ => {}
        }
    }
    Ok((f.to_token_stream().to_string(), plan))
}

fn emit(text: &str, ns: &str) -> Result<String, String> {
    let (parent, _) = ns.rsplit_once('.').ok_or("proxy needs parent namespace")?;
    let (shape, p) = extract(text)?;
    if shape != extract(SOURCE)?.0 {
        return Err("unsupported proxy precedence, cache or privacy semantics".into());
    }
    let mut body = include_str!("proxy.blood").replace("@PARENT@", parent);
    for (i, v) in p.limits.iter().enumerate() {
        body = body.replace(&format!("@N{i}@"), &v.to_string())
    }
    for (i, keys) in p.keys.iter().enumerate() {
        body = body.replace(&format!("@K{i}@"), &format!("{keys:?}"))
    }
    Ok(format!("namespace {ns}\n\n{body}"))
}

pub fn translate(root: &Path, ns: &str) -> Result<String, String> {
    emit(
        &fs::read_to_string(root.join("outbound_proxy.rs")).map_err(|e| e.to_string())?,
        ns,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_in_limits_and_lookup_order_are_compiled() {
        let text = SOURCE
            .replace("from_secs(60)", "from_secs(77)")
            .replace("usize = 256", "usize = 9")
            .replace("\"HTTPS_PROXY\"", "\"HTTP_PROXY\"");
        let code = emit(&text, "test.route").unwrap();
        assert!(
            code.contains("77u64")
                && code.contains("return 9")
                && code.contains("[\"HTTP_PROXY\", \"HTTP_PROXY\", \"ALL_PROXY\"]")
        );
    }
    #[test]
    fn rejects_semantic_drift() {
        for (a, b) in [
            ("expires_at > now", "expires_at >= now"),
            ("usize = 256", "usize = 0"),
            ("!value.is_empty()", "true"),
            ("or_else(||", "or_else(move ||"),
            ("system-proxy-cache-v1", "other"),
            ("HTTPS_PROXY", "SECRET"),
            ("Self::SecureWebSocket", "Self::Https"),
        ] {
            assert!(emit(&SOURCE.replace(a, b), "test.route").is_err(), "{a}");
        }
    }
}
