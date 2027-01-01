//! Link the checked HTTP units as one library, with a separate CA probe.
use super::{array, inside, links, package_contract as contract, string};
use crate::{http_library, target::Target};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

pub(super) const PACKAGE: &str = "codex-http-client";

// Blood's TLS provider is constructed by the caller, not installed through
// the process-global rustls provider from the Rust workspace.
pub(super) fn bound(pkg: &Value, dep: &Value) -> bool {
    pkg["name"] == PACKAGE
        && dep["name"] == "codex-utils-rustls-provider"
        && dep["kind"].is_null()
        && dep["rename"].is_null()
        && dep["optional"] == false
        && dep["features"] == serde_json::json!([])
}

const DEPENDENCIES: &[(&str, bool, &[&str])] = &[
    ("bytes", true, &[]),
    ("codex-utils-rustls-provider", true, &[]),
    ("futures", false, &[]),
    ("http", true, &[]),
    ("http-body", true, &[]),
    ("httpdate", true, &[]),
    ("native-tls", true, &[]),
    ("opentelemetry", true, &[]),
    ("ref-cast", true, &[]),
    (
        "reqwest",
        true,
        &[
            "cookies",
            "gzip",
            "json",
            "rustls-tls",
            "rustls-tls-native-roots",
            "stream",
            "zstd",
        ],
    ),
    ("rustls", false, &["aws_lc_rs", "std"]),
    ("rustls-native-certs", true, &[]),
    ("rustls-pki-types", true, &[]),
    ("serde", true, &["rc", "derive"]),
    ("serde_json", true, &[]),
    ("serde_urlencoded", true, &[]),
    ("sha2", true, &[]),
    ("thiserror", true, &[]),
    ("tokio", true, &["macros", "rt", "time", "sync"]),
    ("tracing", true, &[]),
    ("tracing-opentelemetry", true, &[]),
    ("url", true, &[]),
    ("zstd", true, &[]),
];

pub(super) fn translate(
    root: &Path,
    target: &Target,
    pkg: &Value,
    source: &Path,
    ns: &str,
) -> Result<String, String> {
    if !target.dependency(r#"cfg(target_os = "linux")"#, "")?
        || root.join("http-client/src/lib.rs") != source
    {
        return Err("expected the Linux codex-http-client library".into());
    }
    contract::dependencies(array(pkg, "dependencies")?, DEPENDENCIES)?;
    let dir = source.parent().ok_or("missing HTTP source directory")?;
    contract::check(
        dir,
        target,
        &[("lib.rs", include_str!("http_facade.rs.in"))],
    )?;
    for (path, model) in [
        ("custom_ca.rs", include_str!("http_builders.rs.in")),
        ("outbound_proxy.rs", include_str!("http_routing.rs.in")),
        (
            "route_aware_client_pool.rs",
            include_str!("http_pool_error.rs.in"),
        ),
    ] {
        contract::items(&contract::read(dir, path)?, model).map_err(|e| format!("{path}: {e}"))?;
    }
    // Also constrain sibling inputs read by the per-module front ends.
    for path in ["core/src/client.rs", "model-provider-info/src/lib.rs"] {
        inside(
            root,
            root.join(path).to_str().ok_or("invalid workspace path")?,
        )?;
    }
    for item in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let path = item.map_err(|e| e.to_string())?.path();
        if path.extension().is_some_and(|s| s == "rs") {
            inside(dir, path.to_str().ok_or("invalid HTTP source path")?)?;
        }
    }
    let mut code = include_str!("http_facade.blood").replace("@HTTP@", ns);
    for (name, source) in http_library::translate(root, ns)? {
        if name != http_library::PROBE {
            code.push('\n');
            code.push_str(&source);
        }
    }
    Ok(code)
}

pub(super) fn binary(
    root: &Path,
    unit: &Value,
    own: Option<&links::Library>,
    ns: &str,
) -> Result<String, String> {
    let lib = own
        .filter(|lib| lib.backend == links::Backend::Http)
        .ok_or("missing HTTP library")?;
    if string(unit, "name")? != "custom_ca_probe"
        || inside(root, string(unit, "src_path")?)?
            != root.join("http-client/src/bin/custom_ca_probe.rs")
    {
        return Err("unknown HTTP binary target".into());
    }
    let mut body = http_library::probe(root, &lib.namespace, ns)?;
    if lib.namespace == "app_library" && ns == "program" {
        body.push_str("\npub fn main() -> u8 needs { std.sys.Env, std.sys.Fs, std.sys.Net, std.sys.Clock, std.sys.Poll, std.sys.Random, std.sys.TlsRoots, std.sys.Dns, std.sys.Stdio } fails { std.sys.IoError } {\n    provide { std.tasks.PoolTasks } { probe_main()? }\n}\n");
    }
    Ok(body)
}

pub(super) fn symbols(
    ns: &str,
    types: &mut BTreeMap<String, String>,
    items: &mut links::Items,
    exports: &mut BTreeMap<String, usize>,
) {
    for (name, path) in [
        ("ChatGptRoutingAffinity", "cookies.RoutingPin"),
        ("HttpClient", "request_draft.HttpClient"),
        ("RequestBuilder", "request_draft.RequestBuilder"),
        ("HttpError", "http_errors.RouteAwareRequestError"),
        ("HttpClientBuilder", "client_builder.HttpClientBuilder"),
        ("HttpClientTlsConfig", "client_tls.HttpClientTlsConfig"),
        ("BuildCustomCaTransportError", "BuildCustomCaTransportError"),
        ("StreamError", "http_errors.StreamError"),
        ("TransportError", "http_errors.TransportError"),
        ("CodexHeaderMap", "request_ids.CodexHeaderMap"),
        ("RequestIdSummary", "request_ids.RequestIdSummary"),
        ("DestinationPolicy", "network_policy.DestinationPolicy"),
        ("NetworkPermit", "network_policy.NetworkPermit"),
        ("NetworkPolicy", "network_policy.NetworkPolicy"),
        (
            "NetworkPolicyController",
            "network_policy.NetworkPolicyController",
        ),
        ("NetworkPolicyDenied", "network_policy.NetworkPolicyDenied"),
        (
            "NetworkPolicyRevision",
            "network_policy.NetworkPolicyRevision",
        ),
        ("OpenAiDestination", "hosts.OpenAiDestination"),
        (
            "BuildRouteAwareHttpClientError",
            "BuildRouteAwareHttpClientError",
        ),
        ("ClientRouteClass", "client_tls.ClientRouteClass"),
        ("HttpClientFactory", "factory.HttpClientFactory"),
        ("HttpClientReuseKey", "proxy.HttpClientReuseKey"),
        ("OutboundProxyPolicy", "factory.OutboundProxyPolicy"),
        ("OutboundProxyRoute", "tls_fallback.Route"),
        ("RouteFailureClass", "RouteFailureClass"),
        ("EncodedJsonBody", "request_body.Body"),
        ("PreparedRequestBody", "request_body.Prepared"),
        ("Request", "transport.Request"),
        ("RequestBody", "request_body.Body"),
        ("RequestCompression", "request_body.Compression"),
        ("Response", "transport.Response"),
        ("HttpResponse", "response.HttpResponse"),
        ("RetryAfter", "retry_after.RetryAfter"),
        ("RouteAwareClientPool", "route_pool.Pool<u64>"),
        ("RouteAwareClientPoolError", "RouteAwareClientPoolError"),
        (
            "RouteAwareRequestError",
            "http_errors.RouteAwareRequestError",
        ),
        ("ByteStream", "transport.LiveStream"),
        ("StreamResponse", "transport.LiveStream"),
        ("HttpTransport", "transport.HttpTransport"),
        ("ReqwestTransport", "transport.ReqwestTransport"),
    ] {
        types.insert(name.into(), format!("{ns}.{path}"));
    }
    for name in [
        "CHATGPT_ACCOUNT_ID_HEADER",
        "OPENAI_AGENT_ASSERTION_HEADER",
        "OPENAI_FEDRAMP_HEADER",
        "OPENAI_ORGANIZATION_HEADER",
        "OPENAI_PROJECT_HEADER",
        "RUNTIME_AUTH_HEADERS",
    ] {
        items.insert(
            name.into(),
            (format!("{ns}.headers.rust_const_{name}"), None),
        );
    }
    for (name, arity) in [
        ("validate_endpoint_url", 2),
        ("validate_https_endpoint_url", 2),
        ("classify_openai_api_url", 1),
        ("is_openai_api_url", 1),
        ("is_allowed_chatgpt_host", 1),
        ("with_chatgpt_cloudflare_cookie_store", 1),
        ("bounded_response_bytes", 2),
        ("build_rustls_client_config_with_custom_ca", 0),
        ("maybe_build_rustls_client_config_with_custom_ca", 0),
    ] {
        exports.insert(name.into(), arity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_client_construction_and_route_errors() {
        for (model, old, new) in [
            (
                include_str!("http_builders.rs.in"),
                "builder.no_proxy()",
                "builder",
            ),
            (
                include_str!("http_builders.rs.in"),
                "root_store.add(cert)",
                "root_store.add(other)",
            ),
            (
                include_str!("http_routing.rs.in"),
                "proxy_407",
                "authentication",
            ),
            (include_str!("http_pool_error.rs.in"), "io::Error", "String"),
        ] {
            contract::items(model, model).unwrap();
            assert!(
                contract::items(&model.replace(old, new), model).is_err(),
                "{old}"
            );
        }
    }
}
