//! Check route eligibility and the three independent platform trust domains.
use quote::ToTokens;
use syn::{Expr, ImplItem, Item, Lit, Stmt};

const REFERENCE: &str = include_str!("reuse.rs.in");

fn select(source: &str, part: usize) -> Result<Vec<Item>, String> {
    let file = syn::parse_file(source).map_err(|e| e.to_string())?;
    if file.attrs.iter().any(|a| !a.path().is_ident("doc")) {
        return Err("unexpected reuse module attributes".into());
    }
    let mut items = Vec::new();
    for mut item in file.items {
        let keep = match &mut item {
            Item::Fn(f) => match part {
                0 => f.sig.ident == "reusable_default_proxy",
                1 => matches!(
                    f.sig.ident.to_string().as_str(),
                    "manual_proxies_disabled" | "cf_i32_value" | "system_proxy_settings"
                ),
                _ => matches!(
                    f.sig.ident.to_string().as_str(),
                    "platform_trust" | "trust_settings"
                ),
            },
            Item::Struct(s) => {
                (part == 0 && s.ident == "HttpClientReuseKey")
                    || (part == 2 && s.ident == "PlatformTrust")
            }
            Item::Impl(i)
                if part == 0
                    && matches!(&*i.self_ty,syn::Type::Path(p) if p.path.is_ident("HttpClientFactory")) =>
            {
                i.items
                    .retain(|m| matches!(m,ImplItem::Fn(f) if f.sig.ident=="reuse_key"));
                !i.items.is_empty()
            }
            _ => false,
        };
        if keep {
            if let Item::Struct(s) = &mut item {
                s.attrs.retain(|a| !a.path().is_ident("doc"));
            }
            items.push(item)
        }
    }
    Ok(items)
}

fn plan(sources: [&str; 3]) -> Result<(Vec<String>, Vec<u32>), String> {
    let mut shape = Vec::new();
    let mut domains = Vec::new();
    for (part, source) in sources.into_iter().enumerate() {
        for mut item in select(source, part)? {
            if let Item::Fn(f) = &mut item
                && f.sig.ident == "platform_trust"
            {
                for stmt in &mut f.block.stmts {
                    if let Stmt::Item(Item::Const(c)) = stmt
                        && let Expr::Lit(e) = c.expr.as_mut()
                        && let Lit::Int(n) = &e.lit
                        && n.suffix().is_empty()
                    {
                        let domain = n.base10_parse::<u32>().map_err(|e| e.to_string())?;
                        if domains.contains(&domain) {
                            return Err("duplicate trust domain".into());
                        }
                        domains.push(domain);
                        e.lit = syn::parse_quote!(0);
                    }
                }
            }
            shape.push(item.into_token_stream().to_string());
        }
    }
    Ok((shape, domains))
}

pub fn emit(proxy: &str, mac: &str, roots: &str) -> Result<String, String> {
    let (shape, domains) = plan([proxy, mac, roots])?;
    if domains.len() != 3 || shape != plan([REFERENCE; 3])?.0 {
        return Err("unsupported HTTP pool or trust semantics".into());
    }
    Ok(include_str!("reuse.blood").replace("@DOMAINS@", &format!("{domains:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn domains_follow_the_source_and_policy_drift_fails_closed() {
        let check = |s: &str| emit(s, s, s);
        assert!(
            check(&REFERENCE.replace("ADMIN: u32 = 1", "ADMIN: u32 = 7"))
                .unwrap()
                .contains("[0, 7, 2]")
        );
        for (a, b) in [
            ("ADMIN: u32 = 1", "ADMIN: u32 = 0"),
            ("http && https", "http || https"),
            ("!data.is_null()", "data.is_null()"),
            ("-25263", "-25264"),
            ("NO_PROXY", "ALL_PROXY"),
            ("HTTPSEnable", "SOCKSEnable"),
            ("|| crate::custom_ca", "&& crate::custom_ca"),
        ] {
            let changed = REFERENCE.replace(a, b);
            assert_ne!(changed, REFERENCE);
            assert!(check(&changed).is_err(), "{a}");
        }
    }
}
