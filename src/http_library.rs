//! Assemble the supported HTTP modules without publishing a partial result on error.
use std::{collections::BTreeMap, fs, path::Path};

#[path = "client_builder.rs"]
mod client_builder;
#[path = "client_tls.rs"]
mod client_tls;
#[path = "http_factory.rs"]
mod factory;
#[path = "response_frames.rs"]
mod frames;
#[path = "transport_response.rs"]
mod transport_response;

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn parse(path: &Path) -> Result<syn::File, String> {
    syn::parse_file(&read(path)?).map_err(|e| format!("{}: {e}", path.display()))
}

pub const PROBE: &str = "bin_custom_ca_probe";

pub fn probe(root: &Path, package: &str, ns: &str) -> Result<String, String> {
    use quote::ToTokens;
    let path = root.join("http-client/src/bin/custom_ca_probe.rs");
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let src = crate::cargo::inside(&root, path.to_str().ok_or("invalid probe path")?)?;
    let tokens = |source: &str| -> Result<String, String> {
        let mut f = syn::parse_file(source).map_err(|e| e.to_string())?;
        f.attrs.retain(|a| !a.path().is_ident("doc"));
        Ok(f.into_token_stream().to_string())
    };
    if tokens(&read(&src)?)? != tokens(include_str!("http_probe.rs.in"))? {
        return Err("unsupported custom CA probe".into());
    }
    Ok(include_str!("http_probe.blood")
        .replace("@HTTP@", package)
        .replace("@PROBE@", ns))
}

pub fn translate(root: &Path, package: &str) -> Result<BTreeMap<&'static str, String>, String> {
    let dir = root.join("http-client/src");
    let ns = |name: &str| format!("{package}.{name}");
    let constants = parse(&dir.join("openai_headers.rs"))?;
    let mut units = BTreeMap::new();
    units.insert(
        "headers",
        rust2blood::translate_module(&constants, &ns("headers"))?,
    );
    units.insert("hosts", crate::endpoints::from_dir(&dir, &ns("hosts"))?);
    units.insert(
        "factory",
        factory::emit(
            &read(&dir.join("outbound_proxy.rs"))?,
            &read(&dir.join("route_aware_client_pool.rs"))?,
            package,
        )?,
    );
    units.insert(
        "client_tls",
        client_tls::emit(
            &read(&dir.join("client_tls.rs"))?,
            &read(&dir.join("outbound_proxy.rs"))?,
            package,
        )?,
    );
    units.insert(
        "client_builder",
        client_builder::emit(&read(&dir.join("client_builder.rs"))?, package)?,
    );
    for (name, translate) in [
        (
            "cookies",
            crate::cookies::translate as fn(&Path, &str) -> Result<String, String>,
        ),
        ("proxy", crate::proxy::translate),
        ("tls_fallback", crate::tls_fallback::translate),
        ("request_draft", crate::request_draft::translate),
        ("route_pool", crate::route_pool::translate),
        ("http_errors", crate::http_errors::translate),
    ] {
        units.insert(name, translate(&dir, &ns(name))?);
    }
    let request = read(&dir.join("request.rs"))?;
    units.insert(
        "request_body",
        crate::request_body::translate(
            &request,
            &read(&root.join("core/src/client.rs"))?,
            &ns("request_body"),
        )?,
    );
    units.insert(
        "custom_ca",
        crate::custom_ca::translate(&read(&dir.join("custom_ca.rs"))?, &ns("custom_ca"))?,
    );
    units.insert(
        "retry_after",
        crate::retry_after::translate(&read(&dir.join("retry_after.rs"))?, &ns("retry_after"))?,
    );
    units.insert(
        "request_ids",
        crate::request_ids::translate(&parse(&dir.join("header_map.rs"))?, &ns("request_ids"))?,
    );
    units.insert(
        "provider_headers",
        crate::headers::translate(
            &parse(&root.join("model-provider-info/src/lib.rs"))?,
            &constants,
            &ns("provider_headers"),
            "ModelProviderInfo",
            "create_openai_provider",
        )?,
    );
    units.insert(
        "redirect",
        crate::redirect::translate(
            &read(&dir.join("route_aware_redirect.rs"))?,
            &ns("redirect"),
        )?,
    );
    units.insert(
        "network_policy",
        crate::network_policy::translate(root, &ns("network_policy"))?,
    );
    let response = read(&dir.join("response.rs"))?;
    let mut frames = frames::emit(&response, package)?;
    frames.push_str(&crate::response_limit::frame_readers(&response, package)?);
    units.insert("response", frames);
    let transport = read(&dir.join("transport.rs"))?;
    units.insert(
        "transport",
        transport_response::emit(&transport, &request, package)?,
    );
    units.insert(
        "response_limit",
        crate::response_limit::guarded(
            &transport,
            &ns("response_limit"),
            &response,
            &ns("network_policy"),
        )?,
    );
    units.insert(
        "native_roots",
        crate::native_roots::translate(&read(&dir.join("native_roots.rs"))?, &ns("native_roots"))?,
    );
    units.insert(
        "tunnel",
        include_str!("http_tunnel.blood").replace("@HTTP@", package),
    );
    units.insert(PROBE, probe(root, package, &ns(PROBE))?);
    Ok(units)
}
