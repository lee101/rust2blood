//! Codex's provider, retry, telemetry and eventsource layer over the linked
//! HTTP package. The protocol-specific retry bridge is not part of this crate.
use super::{links, package_contract as contract, string};
use crate::target::Target;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

pub(super) const PACKAGE: &str = "codex-client";
const MODULES: &[(&str, &str)] = &[
    ("lib.rs", include_str!("client_lib.rs.in")),
    ("provider.rs", include_str!("client_provider.rs.in")),
    ("retry.rs", include_str!("client_retry.rs.in")),
    ("sse.rs", include_str!("client_sse.rs.in")),
    ("telemetry.rs", include_str!("client_telemetry.rs.in")),
];

pub(super) fn dependency<'a>(
    entries: &[Value],
    libs: &'a BTreeMap<String, links::Library>,
) -> Result<&'a links::Library, String> {
    contract::dependencies(
        entries,
        &[
            ("codex-http-client", true, &[]),
            ("eventsource-stream", true, &[]),
            ("futures", false, &[]),
            ("http", true, &[]),
            ("rand", true, &[]),
            ("tokio", true, &["macros", "rt", "time", "sync"]),
            ("tracing", true, &[]),
            ("url", true, &[]),
        ],
    )?;
    let http = entries
        .iter()
        .find(|d| d["name"] == "codex-http-client")
        .ok_or("missing client HTTP dependency")?;
    libs.get(string(http, "path")?)
        .filter(|lib| lib.backend == links::Backend::Http && lib.name == "codex_http_client")
        .ok_or_else(|| "missing linked codex-http-client".into())
}

pub(super) fn translate(
    source: &Path,
    target: &Target,
    ns: &str,
    http: &links::Library,
    types: &mut BTreeMap<String, String>,
    items: &mut links::Items,
) -> Result<String, String> {
    if source.file_name().is_none_or(|s| s != "lib.rs") {
        return Err("expected codex-client lib.rs".into());
    }
    contract::check(
        source.parent().ok_or("missing client root")?,
        target,
        MODULES,
    )?;
    // Preserve the identity of re-exported HTTP types. Emitting a second copy
    // of these structs would make callers' request/response types incompatible.
    types.extend(http.types.clone());
    items.extend(http.items.clone());
    for (name, arity) in &http.exports {
        items.insert(
            name.clone(),
            (format!("{}.{name}", http.namespace), Some(*arity)),
        );
    }
    for (original, alias) in [
        ("HttpClient", "CodexHttpClient"),
        ("RequestBuilder", "CodexRequestBuilder"),
    ] {
        types.insert(
            alias.into(),
            http.types
                .get(original)
                .ok_or("missing re-exported HTTP type")?
                .clone(),
        );
    }
    for name in [
        "Provider",
        "RetryConfig",
        "RetryOn",
        "RetryOperation",
        "RetryPolicy",
        "RequestTelemetry",
    ] {
        types.insert(name.into(), format!("{ns}.{name}"));
    }
    items.insert(
        "backoff".into(),
        (format!("{ns}.jittered_backoff"), Some(2)),
    );
    Ok(concat!(
        include_str!("client.blood"),
        include_str!("client_live.blood")
    )
    .replace("@CLIENT@", ns)
    .replace("@HTTP@", &http.namespace))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cargo::provider_services::check;
    #[test]
    fn refuses_client_contract_drift() {
        let target = Target::parse(
            "target_arch=\"x86_64\"\ntarget_os=\"linux\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        for (module, old, new) in [
            ("lib.rs", "as CodexHttpClient", "as Client"),
            ("provider.rs", "\"wss\"", "\"https\""),
            (
                "retry.rs",
                "attempt >= max_attempts",
                "attempt > max_attempts",
            ),
            ("retry.rs", "0.9..1.1", "0.8..1.1"),
            ("sse.rs", "timeout(idle_timeout", "timeout(Duration::ZERO"),
            ("telemetry.rs", "fn on_dispatch", "fn dispatched"),
        ] {
            let model = MODULES.iter().find(|(name, _)| *name == module).unwrap().1;
            check(&target, model, model).unwrap();
            assert!(
                check(&target, &model.replace(old, new), model).is_err(),
                "{module}: {old}"
            );
        }
    }
}
