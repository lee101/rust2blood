//! Project a checked monotonic deadline type. Keep wall and monotonic clock
//! reads in source order and distinguish an expired deadline from no advice.
use quote::ToTokens;
use std::collections::BTreeMap;
use syn::{ImplItem, Item};

fn pattern() -> syn::File {
    syn::parse_quote! {
        use http::HeaderMap;
        use http::header::RETRY_AFTER;
        use std::time::Duration;
        use std::time::SystemTime;
        use tokio::time::Instant;
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub struct __Type(Instant);
        impl __Type {
            pub fn from_delay(__delay:Duration)->Option<Self>{
                Instant::now().checked_add(__delay).map(Self)
            }
            pub fn from_headers(__headers:&HeaderMap)->Option<Self>{
                Self::from_header(__headers.get(RETRY_AFTER)?.to_str().ok()?)
            }
            pub fn from_header(__value:&str)->Option<Self>{
                let __now=SystemTime::now();
                let __received=Instant::now();
                let __value=__value.trim();
                let __delay=if !__value.is_empty() && __value.bytes().all(|__byte| __byte.is_ascii_digit()){
                    Duration::from_secs(__value.parse().ok()?)
                }else{
                    httpdate::parse_http_date(__value).ok()?.duration_since(__now).unwrap_or_default()
                };
                __received.checked_add(__delay).map(Self)
            }
            pub fn deadline(self)->Instant{self.0}
            pub fn remaining_delay(self)->Duration{self.0.saturating_duration_since(Instant::now())}
        }
    }
}

pub fn translate(source: &str, ns: &str) -> Result<String, String> {
    let mut file = syn::parse_file(source).map_err(|e| e.to_string())?;
    let docs = |a: &syn::Attribute| !a.path().is_ident("doc");
    file.attrs.retain(docs);
    file.items.retain(|item| {
        let Item::Mod(module) = item else { return true };
        let test_only = module.attrs.iter().any(|a| {
            a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|i| i == "test")
        });
        module.content.is_some() || !test_only
    });
    for item in &mut file.items {
        match item {
            Item::Struct(s) => s.attrs.retain(docs),
            Item::Impl(block) => {
                for method in &mut block.items {
                    if let ImplItem::Fn(f) = method {
                        f.attrs.retain(docs)
                    }
                }
            }
            _ => {}
        }
    }
    let mut names = BTreeMap::new();
    if !crate::pattern::fits(
        pattern().into_token_stream(),
        file.into_token_stream(),
        &mut names,
    ) {
        return Err("unsupported retry advice parser, clock order or deadline arithmetic".into());
    }
    let ty = &names["__Type"];
    if !crate::ident(ty) || ty == "TimeParts" {
        return Err("invalid retry type".into());
    }
    Ok(format!(
        "namespace {ns}\n\n{}",
        include_str!("retry_after.blood").replace("RETRY_TYPE", ty)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unchecked_or_restarted_deadlines() {
        let source = pattern()
            .into_token_stream()
            .to_string()
            .replace("__Type", "DelayHint");
        let code = translate(&source, "demo").unwrap();
        assert!(code.contains("pub struct DelayHint"));
        for (from, to) in [
            ("checked_add", "add"),
            ("Instant :: now", "Instant :: later"),
            ("unwrap_or_default", "unwrap"),
            ("trim", "trim_start"),
            ("saturating_duration_since", "duration_since"),
            ("SystemTime", "Instant"),
            ("from_secs", "from_millis"),
            ("RETRY_AFTER", "DATE"),
            ("is_ascii_digit", "is_ascii"),
        ] {
            assert!(source.contains(from), "missing pattern {from}");
            assert!(
                translate(&source.replace(from, to), "demo").is_err(),
                "{from}"
            );
        }
    }
}
