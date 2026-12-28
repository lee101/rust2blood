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

// CFNetwork returns ordered candidates. Preserve the Rust distinction between
// an empty list (direct) and one where no supported entry could be resolved.
fn platform(text: &str) -> Result<(String, u64), String> {
    let mut file = syn::parse_file(text).map_err(|e| e.to_string())?;
    file.attrs.retain(|a| !a.path().is_ident("doc"));
    file.items.retain(|i| match i {
        Item::Const(c) => c.ident == "PAC_EXECUTION_TIMEOUT",
        Item::Fn(f) => matches!(
            f.sig.ident.to_string().as_str(),
            "proxy_array_decision"
                | "proxy_entry_decision"
                | "pac_decision"
                | "concrete_proxy_entry"
                | "bracket_ipv6_host"
        ),
        Item::Enum(e) => e.ident == "ProxyEntryDecision",
        _ => false,
    });
    let bad = "unsupported PAC timeout";
    let Some(Item::Const(c)) = file.items.first_mut() else {
        return Err(bad.into());
    };
    let Expr::Call(call) = c.expr.as_mut() else {
        return Err(bad.into());
    };
    let Some(Expr::Lit(l)) = call.args.first_mut() else {
        return Err(bad.into());
    };
    let Lit::Int(n) = &l.lit else {
        return Err(bad.into());
    };
    let seconds = n.base10_parse::<u64>().map_err(|e| e.to_string())?;
    if !n.suffix().is_empty() || !(1..=60).contains(&seconds) {
        return Err(bad.into());
    }
    l.lit = syn::parse_quote!(1);
    Ok((file.to_token_stream().to_string(), seconds))
}

fn macos(text: &str) -> Result<String, String> {
    let (shape, timeout) = platform(text)?;
    if shape != platform(include_str!("proxy_macos.rs.in"))?.0 {
        return Err("unsupported CFNetwork proxy selection semantics".into());
    }
    Ok(include_str!("proxy_macos.blood").replace("@TIMEOUT@", &timeout.to_string()))
}

pub fn translate(root: &Path, ns: &str) -> Result<String, String> {
    let read = |name: &str| fs::read_to_string(root.join(name)).map_err(|e| format!("{name}: {e}"));
    let proxy = read("outbound_proxy.rs")?;
    let mac = read("outbound_proxy/macos.rs")?;
    let mut body = emit(&proxy, ns)?;
    body.push_str(&macos(&mac)?);
    body.push_str(&crate::proxy_windows::emit(
        &proxy,
        &read("outbound_proxy/windows.rs")?,
    )?);
    body.push_str(&crate::reuse::emit(
        &proxy,
        &mac,
        &read("native_roots.rs")?,
    )?);
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_platform_priority_and_compiles_pac_timeout() {
        let template = include_str!("proxy_macos.rs.in");
        assert!(
            macos(&template.replace("from_secs(5)", "from_secs(8)"))
                .unwrap()
                .contains("return 8")
        );
        for (from, to) in [
            ("from_secs(5)", "from_secs(0)"),
            ("kCFProxyTypeHTTPS", "kCFProxyTypeSOCKS"),
            ("port > 0", "port >= 0"),
            ("saw_unsupported = true", "saw_unsupported = false"),
        ] {
            assert!(macos(&template.replace(from, to)).is_err(), "{from}");
        }
    }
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
