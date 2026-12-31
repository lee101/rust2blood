//! Checked Ollama stream, model and progress logic over the host route-pool service.
use super::{
    context_ids,
    oss_http::{self, Dependency},
};
use crate::target::Target;
use serde_json::Value;
use std::path::Path;

pub const PACKAGE: &str = "codex-ollama";
const SOURCES: &[(&str, &str)] = &[
    ("lib.rs", include_str!("ollama/lib.rs.in")),
    ("client.rs", include_str!("ollama/client.rs.in")),
    ("line_buffer.rs", include_str!("ollama/line_buffer.rs.in")),
    ("parser.rs", include_str!("ollama/parser.rs.in")),
    ("pull.rs", include_str!("ollama/pull.rs.in")),
    ("url.rs", include_str!("ollama/url.rs.in")),
];
pub(super) const EXTERNAL: &[Dependency] = &[
    ("async-stream", "^0.3.6", true, &[]),
    ("bytes", "^1.10.1", true, &[]),
    ("futures", "^0.3", false, &[]),
    ("memchr", "^2.7.6", true, &[]),
    (
        "rustls",
        "^0.23.46",
        false,
        &["aws_lc_rs", "std", "prefer-post-quantum"],
    ),
    ("semver", "^1.0", true, &[]),
    ("serde_json", "^1.0.157", true, &["arbitrary_precision"]),
    (
        "tokio",
        "^1",
        true,
        &["io-std", "macros", "process", "rt-multi-thread", "signal"],
    ),
    ("tracing", "^0.1.44", true, &["log"]),
];
const ERROR_EXPORT: &str = "pub use crate::route_aware_client_pool::RouteAwareRequestError;";
const ROUTE: &str = r#"
#[derive(Debug, thiserror::Error)]
pub enum RouteAwareRequestError {
    #[error(transparent)]
    Policy(#[from] NetworkPolicyDenied),
    #[error(transparent)]
    Request(#[from] reqwest::Error),
    #[error(transparent)]
    Route(#[from] RouteAwareClientPoolError),
    #[error("failed to build route-aware request: {0}")]
    Build(String),
    #[error("redirect target uses unsupported URL scheme: {0}")]
    UnsupportedRedirectScheme(String),
    #[error("too many redirects")]
    TooManyRedirects,
    #[error("route-aware request timed out")]
    Timeout,
}
impl RouteAwareClientPool {
    pub fn with_legacy_custom_ca_fallback(mut self) -> Self {
        self.custom_ca_fallback = CustomCaFallback::LegacyTransportDefault;
        self
    }
}
"#;

pub(super) fn check_route(exports: &syn::File, source: &str) -> Result<(), String> {
    context_ids::require(exports, ERROR_EXPORT).map_err(|_| "missing Ollama route error export")?;
    let mut pool = context_ids::parse(source)?;
    for item in &mut pool.items {
        if let syn::Item::Impl(block) = item {
            block.items.retain(|method| matches!(method,syn::ImplItem::Fn(f) if f.sig.ident=="with_legacy_custom_ca_fallback"));
        }
    }
    context_ids::require(&pool, ROUTE)
        .map_err(|_| "unsupported Ollama route or custom CA fallback".into())
}

pub fn translate(
    root: &Path,
    ns: &str,
    target: &Target,
    pkg: &Value,
    members: &[&Value],
) -> Result<String, String> {
    oss_http::verify(root, target, pkg, members, EXTERNAL, SOURCES)?;
    Ok(format!(
        "namespace {ns}\n\n{}",
        concat!(
            include_str!("ollama.blood"),
            "\n",
            include_str!("semver.blood"),
            "\n",
            include_str!("json_surrogates.blood")
        )
    ))
}

#[cfg(test)]
mod tests {
    use super::super::provider_services::check;
    use super::*;

    #[test]
    fn rejects_ollama_behavior_changes_in_every_module() {
        let target=Target::parse("unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"\ntarget_env=\"gnu\"").unwrap();
        for ((name, src), token) in SOURCES.iter().zip([
            "0, 13, 4",
            "/api/pull",
            "split_to",
            "success",
            "on_event",
            "/v1",
        ]) {
            check(&target, src, src).unwrap();
            assert!(
                check(&target, &src.replace(token, "other"), src).is_err(),
                "{name}"
            );
        }
    }

    #[test]
    fn requires_ollama_route_error_and_custom_ca_fallback() {
        let exports = context_ids::parse(ERROR_EXPORT).unwrap();
        check_route(&exports, ROUTE).unwrap();
        assert!(check_route(&context_ids::parse("").unwrap(), ROUTE).is_err());
        for token in ["RouteAwareClientPoolError", "LegacyTransportDefault"] {
            assert!(check_route(&exports, &ROUTE.replace(token, "Other")).is_err());
        }
    }
}
