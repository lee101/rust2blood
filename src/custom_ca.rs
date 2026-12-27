//! Extract Codex's CA selection and bundle parsing independently of TLS client builders.
use quote::ToTokens;
use syn::{Expr, Item, Lit, visit_mut::VisitMut};

const POLICY: &str = include_str!("custom_ca.rs.in");
type Result<T> = std::result::Result<T, String>;
#[derive(Default)]
struct Inputs(Vec<String>);
impl VisitMut for Inputs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !(a.path().is_ident("doc") && matches!(a.meta, syn::Meta::NameValue(_))));
    }
    fn visit_item_const_mut(&mut self, c: &mut syn::ItemConst) {
        if let Expr::Lit(e) = &mut *c.expr
            && let Lit::Str(v) = &mut e.lit
        {
            self.0.push(v.value());
            *v = syn::parse_quote!("");
        }
    }
}
fn policy(src: &str) -> Result<(String, Vec<String>)> {
    let mut f = syn::parse_file(src).map_err(|e| e.to_string())?;
    f.items.retain(|item| match item {
        Item::Const(c) => c.ident == "CODEX_CA_CERT_ENV" || c.ident == "SSL_CERT_FILE_ENV",
        Item::Type(t) => t.ident == "PemSection",
        Item::Trait(t) => t.ident == "EnvSource",
        Item::Struct(s) => s.ident == "ProcessEnv" || s.ident == "ConfiguredCaBundle",
        Item::Enum(e) => e.ident == "NormalizedPem",
        Item::Impl(i) => {
            let syn::Type::Path(t) = &*i.self_ty else {
                return false;
            };
            ["ProcessEnv", "ConfiguredCaBundle", "NormalizedPem"]
                .iter()
                .any(|n| t.path.is_ident(n))
        }
        Item::Fn(fun) => matches!(
            fun.sig.ident.to_string().as_str(),
            "has_custom_trust" | "first_der_item" | "der_item_length"
        ),
        _ => false,
    });
    let mut inputs = Inputs::default();
    inputs.visit_file_mut(&mut f);
    Ok((f.into_token_stream().to_string(), inputs.0))
}
pub fn translate(source: &str, ns: &str) -> Result<String> {
    let (syntax, names) = policy(source)?;
    if syntax != policy(POLICY)?.0 {
        return Err("unsupported CA selection or certificate extraction policy".into());
    }
    let [primary, fallback] = names.as_slice() else {
        return Err("missing CA variable names".into());
    };
    if primary == fallback
        || names.iter().any(|name| {
            name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        })
    {
        return Err("invalid CA variable name".into());
    }
    let code = include_str!("custom_ca.blood")
        .replace("@primary@", primary)
        .replace("@fallback@", fallback);
    Ok(format!("namespace {ns}\n\n{code}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uses_source_variable_names() {
        let body = translate(&POLICY.replace("CODEX_CA_CERTIFICATE", "APP_CA"), "test_ca").unwrap();
        assert!(body.contains("\"APP_CA\"") && !body.contains("CODEX_CA_CERTIFICATE"));
    }
    #[test]
    fn refuses_policy_changes() {
        for (old, new) in [
            ("CODEX_CA_CERTIFICATE", "bad-name"),
            ("CODEX_CA_CERTIFICATE", "SSL_CERT_FILE"),
            ("!value.is_empty()", "value.is_empty()"),
            ("checked_mul(256)", "checked_mul(16)"),
            ("first_der_item(der)", "Some(der)"),
            ("SectionKind::Certificate", "SectionKind::Crl"),
        ] {
            assert!(
                translate(&POLICY.replace(old, new), "demo").is_err(),
                "{old}"
            );
        }
    }
}
