//! Bind the reviewed Linux bridge only while both its routing and Cargo
//! contracts match. In particular, never drop a change to its Origin gate.
use super::{array, context_ids::parse, inside, string};
use crate::target::Target;
use quote::ToTokens;
use serde_json::{Value, json};
use std::{fs, path::Path};

pub const PACKAGE: &str = "codex-otel-trace-websocket";
const SOURCE: &str = include_str!("trace_bridge.rs.in");

fn dependencies(entries: &[Value]) -> bool {
    let expected = [
        ("anyhow", "^1", true, &[][..]),
        ("axum", "^0.8", false, &["http1", "tokio", "ws"][..]),
        ("futures", "^0.3", false, &[][..]),
        ("tokio", "^1", true, &["macros", "net", "rt", "sync"][..]),
        ("tracing", "^0.1.44", true, &[][..]),
    ];
    entries.len() == expected.len()
        && expected.iter().all(|&(name, req, defaults, features)| {
            entries.iter().any(|d| {
                d["name"] == name
                    && d["req"] == req
                    && d["uses_default_features"] == defaults
                    && d["features"] == json!(features)
                    && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                    && d["optional"] == false
                    && d["kind"].is_null()
                    && d["target"].is_null()
                    && d["rename"].is_null()
                    && d["path"].is_null()
                    && d["registry"].is_null()
            })
        })
}

fn check(target: &Target, source: &str) -> Result<(), String> {
    let mut active = parse(source)?;
    target.resolve(&mut active)?;
    if active.into_token_stream().to_string() != parse(SOURCE)?.into_token_stream().to_string() {
        return Err("unsupported OTEL trace bridge implementation".into());
    }
    Ok(())
}

pub fn translate(
    dir: &Path,
    pkg: &Value,
    ns: &str,
    target: &Target,
    entries: &[Value],
) -> Result<String, String> {
    if !target.dependency(r#"cfg(all(unix,not(windows),target_os="linux"))"#, "")? {
        return Err("OTEL trace bridge requires a Linux target".into());
    }
    let [lib] = array(pkg, "targets")? else {
        return Err("expected exactly one OTEL trace bridge library".into());
    };
    let source = inside(dir, string(lib, "src_path")?)?;
    if source != dir.join("src/lib.rs")
        || lib["kind"] != json!(["lib"])
        || lib["name"] != "codex_otel_trace_websocket"
        || lib["edition"] != "2024"
        || !dependencies(entries)
    {
        return Err("unsupported OTEL trace bridge library or dependencies".into());
    }
    check(
        target,
        &fs::read_to_string(source).map_err(|e| e.to_string())?,
    )?;
    let body = include_str!("trace_bridge.blood");
    if body.trim().is_empty() {
        return Err("missing OTEL trace bridge backend".into());
    }
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(os: &str) -> Target {
        Target::parse(&format!(
            "unix\ntarget_os=\"{os}\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\""
        ))
        .unwrap()
    }

    #[test]
    fn rejects_foreign_targets_before_reading_sources() {
        let err =
            translate(Path::new("."), &Value::Null, "demo", &target("macos"), &[]).unwrap_err();
        assert!(err.contains("Linux target"));
    }

    #[test]
    fn rejects_routing_policy_and_lifecycle_drift() {
        let linux = target("linux");
        check(&linux, &format!("{SOURCE}\n#[cfg(test)] mod tests;")).unwrap();
        for (from, to) in [
            ("1_024", "8"),
            ("4 * 1024 * 1024", "512"),
            ("127.0.0.1:0", "127.0.0.1:7777"),
            (
                "post(receive_otlp_trace_batch)",
                "any(receive_otlp_trace_batch)",
            ),
            ("contains_key(ORIGIN)", "contains_key(CONTENT_TYPE)"),
            ("StatusCode::FORBIDDEN", "StatusCode::OK"),
            (
                "Message::Binary(batch.into())",
                "Message::Text(batch.into())",
            ),
            (".join_next()", ".join_all()"),
        ] {
            assert!(
                check(&linux, &SOURCE.replacen(from, to, 1)).is_err(),
                "{from}"
            );
        }
    }

    #[test]
    fn requires_exact_runtime_dependencies() {
        let deps = [
            ("axum", "^0.8", false, json!(["http1", "tokio", "ws"])),
            ("tokio", "^1", true, json!(["macros", "net", "rt", "sync"])),
            ("anyhow", "^1", true, json!([])),
            ("futures", "^0.3", false, json!([])),
            ("tracing", "^0.1.44", true, json!([])),
        ]
        .map(|(name, req, defaults, features)| {
            json!({
                "name":name, "req":req, "uses_default_features":defaults, "features":features,
                "optional":false, "source":"registry+https://github.com/rust-lang/crates.io-index"
            })
        });
        assert!(dependencies(&deps));
        assert!(!dependencies(&deps[1..]));
        for (field, value) in [
            ("req", json!("^0.9")),
            ("features", json!(["http1", "tokio"])),
            ("uses_default_features", json!(true)),
            ("optional", json!(true)),
            ("rename", json!("server")),
            ("kind", json!("dev")),
            ("target", json!("cfg(unix)")),
            ("path", json!("/other")),
            ("source", json!(null)),
        ] {
            let mut changed = deps.clone();
            changed[0][field] = value;
            assert!(!dependencies(&changed), "{field}");
        }
        let mut duplicate = deps.clone();
        duplicate[0] = duplicate[1].clone();
        assert!(!dependencies(&duplicate));
    }
}
