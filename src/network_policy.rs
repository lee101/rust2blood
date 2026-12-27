//! Lower the HTTP permission lifecycle and TUI's server allowlist intersection.
//! Compare the complete controller and permit logic, including async cancellation.
//! Only secure-scheme subsets and error text are data, never extra permissions.
use quote::ToTokens;
use std::{collections::BTreeMap, path::Path};
use syn::{Item, Token, parse::Parser, visit_mut::VisitMut};
type Result<T> = std::result::Result<T, String>;
const CORE: &str = include_str!("network_policy.rs.in");
const REQUIREMENTS: &str = include_str!("network_requirements.rs.in");
#[derive(Default)]
struct Inputs {
    schemes: Vec<String>,
    messages: BTreeMap<String, String>,
}
impl VisitMut for Inputs {
    fn visit_attributes_mut(&mut self, a: &mut Vec<syn::Attribute>) {
        a.retain(|a| !a.path().is_ident("doc"));
    }
    fn visit_item_enum_mut(&mut self, e: &mut syn::ItemEnum) {
        syn::visit_mut::visit_item_enum_mut(self, e);
        if e.ident != "NetworkPolicyDenied" {
            return;
        }
        for v in &mut e.variants {
            for attr in &mut v.attrs {
                if attr.path().is_ident("error")
                    && let Ok(lit) = attr.parse_args::<syn::LitStr>()
                {
                    self.messages.insert(v.ident.to_string(), lit.value());
                    *attr = syn::parse_quote!(#[error("")]);
                }
            }
        }
    }
    fn visit_macro_mut(&mut self, m: &mut syn::Macro) {
        if !m.path.is_ident("matches") {
            return;
        }
        let parser = |s: syn::parse::ParseStream<'_>| {
            let expr = s.parse::<syn::Expr>()?;
            s.parse::<Token![,]>()?;
            let values =
                syn::punctuated::Punctuated::<syn::LitStr, Token![|]>::parse_separated_nonempty(s)?;
            Ok((expr, values))
        };
        if let Ok((expr, vals)) = parser.parse2(m.tokens.clone())
            && expr.to_token_stream().to_string() == "url . scheme ()"
        {
            self.schemes = vals.into_iter().map(|x| x.value()).collect();
            m.tokens = quote::quote!(url.scheme(), "");
        }
    }
}
fn parse(src: &str) -> Result<syn::File> {
    syn::parse_file(src).map_err(|e| e.to_string())
}
fn controller(src: &str) -> Result<(String, Inputs)> {
    let mut file = parse(src)?;
    let mut inputs = Inputs::default();
    inputs.visit_file_mut(&mut file);
    Ok((file.into_token_stream().to_string(), inputs))
}
fn emit(src: &str, ns: &str) -> Result<String> {
    let (shape, data) = controller(src)?;
    if shape != controller(CORE)?.0
        || data.schemes.is_empty()
        || data
            .schemes
            .iter()
            .any(|s| !matches!(s.as_str(), "https" | "wss"))
    {
        return Err("unsupported HTTP network policy".into());
    }
    let schemes = data
        .schemes
        .iter()
        .map(|s| format!("url.scheme == \"{s}\""))
        .collect::<Vec<_>>()
        .join(" || ");
    let mut code = format!(
        "namespace {ns}\n{}",
        include_str!("network_policy.blood").replace("@SCHEMES@", &schemes)
    );
    for (name, key) in [
        ("Unavailable", "UNAVAILABLE"),
        ("Destination", "DESTINATION"),
        ("Revoked", "REVOKED"),
        ("UnsupportedTransport", "UNSUPPORTED"),
    ] {
        let msg = data
            .messages
            .get(name)
            .ok_or("missing network denial message")?;
        if msg.is_empty()
            || msg
                .chars()
                .any(|v| v.is_control() || matches!(v, '@' | '$' | '\\' | '"'))
        {
            return Err("unsupported network denial text".into());
        }
        code = code.replace(&format!("@{key}@"), msg);
    }
    Ok(code)
}

fn requirements(src: &str) -> Result<BTreeMap<String, String>> {
    let mut file = parse(src)?;
    Inputs::default().visit_file_mut(&mut file);
    let mut found = BTreeMap::new();
    for item in file.items {
        let key = match &item {
            Item::Struct(s) if s.ident == "ApplicationNetworkRequirements" => "rules",
            Item::Enum(e) if e.ident == "NetworkDomainPermission" => "permissions",
            Item::Impl(i)
                if i.trait_.is_none()
                    && i.self_ty.to_token_stream().to_string() == "NetworkPolicy" =>
            {
                for member in &i.items {
                    if let syn::ImplItem::Fn(f) = member
                        && f.sig.ident == "destinations"
                    {
                        let mut selected = i.clone();
                        selected.items = vec![member.clone()];
                        if found
                            .insert(
                                "destinations".into(),
                                selected.into_token_stream().to_string(),
                            )
                            .is_some()
                        {
                            return Err("duplicate network projection".into());
                        }
                    }
                }
                continue;
            }
            _ => continue,
        };
        if found
            .insert(key.into(), item.into_token_stream().to_string())
            .is_some()
        {
            return Err("duplicate network requirement type".into());
        }
    }
    Ok(found)
}
pub fn translate(root: &Path, ns: &str) -> Result<String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let read = |path: &str| {
        let file = root.join(path);
        let file =
            crate::cargo::inside(&root, file.to_str().ok_or("invalid network policy path")?)?;
        std::fs::read_to_string(file).map_err(|e| e.to_string())
    };
    let expected = requirements(REQUIREMENTS)?;
    for (key, path) in [
        (
            "destinations",
            "tui/src/app_server_session/network_policy.rs",
        ),
        (
            "rules",
            "app-server-protocol/src/protocol/v2/application.rs",
        ),
        (
            "permissions",
            "app-server-protocol/src/protocol/v2/config.rs",
        ),
    ] {
        let actual = requirements(&read(path)?)?;
        if !actual.contains_key(key) || actual.get(key) != expected.get(key) {
            return Err(format!("unsupported application network rules: {key}"));
        }
    }
    emit(&read("http-client/src/network_policy.rs")?, ns)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guards_are_checked_and_schemes_cannot_expand() {
        let narrowed = emit(&CORE.replace("\"https\" | \"wss\"", "\"https\""), "p").unwrap();
        assert!(!narrowed.contains("url.scheme == \"wss\""));
        for (old, new) in [
            ("\"wss\"", "\"http\""),
            ("state.revision != revision.0", "false"),
            ("!destination.allowed_by(policy)", "false"),
            ("account != state.account", "false"),
            ("biased;", ""),
            ("existing.intersection", "existing.union"),
        ] {
            let changed = CORE.replace(old, new);
            assert_ne!(changed, CORE);
            assert!(emit(&changed, "p").is_err(), "{old}");
        }
    }
    #[test]
    fn server_intersection_is_required() {
        let changed = REQUIREMENTS.replace("allowed_hosts.contains(host)", "true");
        assert_ne!(
            requirements(REQUIREMENTS).unwrap(),
            requirements(&changed).unwrap()
        );
    }
}
