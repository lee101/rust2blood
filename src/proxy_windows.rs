//! Validate WinHTTP discovery and compile the proxy directive aliases from
//! the same Rust match patterns used by the source parser.
use std::collections::BTreeSet;
use syn::{Item, Pat, visit_mut::VisitMut};

const TEMPLATE: &str = include_str!("proxy_windows.rs.in");

fn selected(source: &str, platform: bool) -> Result<Vec<Item>, String> {
    let file = syn::parse_file(source).map_err(|e| e.to_string())?;
    if file.attrs.iter().any(|a| !a.path().is_ident("doc")) {
        return Err("unexpected proxy module attributes".into());
    }
    Ok(file
        .items
        .into_iter()
        .filter(|item| match item {
            Item::Fn(f) if platform => matches!(
                f.sig.ident.to_string().as_str(),
                "resolve"
                    | "resolve_with_pac_url"
                    | "resolve_with_auto_detect"
                    | "resolve_with_winhttp_options"
                    | "proxy_list_decision"
                    | "current_user_ie_proxy_config"
                    | "proxy_bypass_matches_origin"
            ),
            Item::Fn(f) => matches!(
                f.sig.ident.to_string().as_str(),
                "no_proxy_matches_origin"
                    | "no_proxy_entry_matches_origin"
                    | "wildcard_host_match"
                    | "parse_proxy_list"
                    | "parse_proxy_token"
                    | "parse_proxy_key_token"
                    | "proxy_url_from_hostport"
            ),
            Item::Enum(e) => !platform && e.ident == "ParsedProxyListDecision",
            _ => false,
        })
        .collect())
}

#[derive(Default)]
struct Directives(Vec<Vec<String>>);
impl VisitMut for Directives {
    fn visit_arm_mut(&mut self, arm: &mut syn::Arm) {
        let mut names = vec![];
        let pats: Vec<&Pat> = match &arm.pat {
            Pat::Or(p) if p.attrs.is_empty() && p.leading_vert.is_none() => {
                p.cases.iter().collect()
            }
            other => vec![other],
        };
        for pat in pats {
            let Pat::Lit(l) = pat else { return };
            let syn::Lit::Str(s) = &l.lit else { return };
            if !l.attrs.is_empty() || !s.suffix().is_empty() {
                return;
            }
            names.push(s.value());
        }
        self.0.push(names);
        arm.pat = syn::parse_quote!(_);
    }
}

fn normalize(items: &mut [Item]) -> Result<Vec<Vec<String>>, String> {
    let mut groups = Directives::default();
    for item in items.iter_mut() {
        if matches!(item,Item::Fn(f) if f.sig.ident=="parse_proxy_token") {
            groups.visit_item_mut(item)
        }
    }
    let mut unique = BTreeSet::new();
    if groups.0.len() != 3
        || groups.0.iter().flatten().any(|s| {
            s.is_empty()
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                || !unique.insert(s)
        })
    {
        return Err("invalid WinHTTP directive aliases".into());
    }
    Ok(groups.0)
}

fn tokens(items: &[Item]) -> String {
    quote::quote!(#(#items)*).to_string()
}

pub fn emit(common: &str, win: &str) -> Result<String, String> {
    let mut items = selected(common, false)?;
    items.extend(selected(win, true)?);
    let aliases = normalize(&mut items)?;
    // Confirm the outer two-word classifier recognizes exactly the same names.
    let pattern = aliases
        .iter()
        .flatten()
        .map(|s| format!("{s:?}"))
        .collect::<Vec<_>>()
        .join(" | ");
    let source = TEMPLATE.replace(
        r#""proxy" | "http" | "https" | "socks" | "socks4" | "socks5""#,
        &pattern,
    );
    let mut expected = syn::parse_file(&source).map_err(|e| e.to_string())?.items;
    normalize(&mut expected)?;
    if tokens(&items) != tokens(&expected) {
        return Err("unsupported Windows proxy discovery, bypass or directive semantics".into());
    }
    let mut code = include_str!("proxy_windows.blood").to_string();
    for (i, group) in aliases.iter().enumerate() {
        code = code.replace(
            &format!("@GROUP{i}@"),
            &group
                .iter()
                .map(|k| format!("name == {k:?}"))
                .collect::<Vec<_>>()
                .join(" || "),
        );
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verifies_both_classifier_and_dispatch_and_preserves_winhttp_policy() {
        let input = TEMPLATE.replace("\"socks4\"", "\"socks4a\"");
        assert!(emit(&input, &input).unwrap().contains("\"socks4a\""));
        for (from, to) in [
            ("socks4", "socks4a"),
            (
                "fAutoLogonIfChallenged: FALSE",
                "fAutoLogonIfChallenged: TRUE",
            ),
            ("!origin.host.contains", "origin.host.contains"),
            ("port != origin.port", "port == origin.port"),
        ] {
            let bad = TEMPLATE.replacen(from, to, 1);
            assert!(emit(&bad, &bad).is_err(), "{from}");
        }
    }
}
