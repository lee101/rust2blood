//! GNU/Linux credential-store policy. Only the external keyring operations
//! are host services; the public mock is part of the production contract.
use super::{array, inside, provider_services::check, string};
use crate::target::Target;
use serde_json::{Value, json};
use std::{fs, path::Path};

pub const PACKAGE: &str = "codex-keyring-store";
const SOURCES: &[(&str, &str)] = &[
    ("lib.rs", include_str!("keyring/lib.rs.in")),
    ("error_kind.rs", include_str!("keyring/error_kind.rs.in")),
    (
        "secret_service_read.rs",
        include_str!("keyring/secret_service_read.rs.in"),
    ),
];
const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";

fn dependencies(entries: &[Value]) -> bool {
    // Cargo's active graph keeps the general and Linux-only keyring
    // declarations separate. Require both rather than matching by name.
    let expected: &[(&str, &str, bool, &[&str])] = &[
        ("keyring", "^3.6", false, &["crypto-rust"]),
        ("keyring", "^3.6", false, &["linux-native-async-persistent"]),
        ("secret-service", "^4", true, &[]),
        ("tracing", "^0.1.44", true, &[]),
    ];
    entries.len() == expected.len()
        && expected.iter().all(|&(name, req, defaults, features)| {
            entries.iter().any(|d| {
                d["name"] == name
                    && d["req"] == req
                    && d["source"] == REGISTRY
                    && d["kind"].is_null()
                    && d["target"].is_null()
                    && d["rename"].is_null()
                    && d["path"].is_null()
                    && d["optional"] == false
                    && d["uses_default_features"] == defaults
                    && d["features"] == json!(features)
            })
        })
}

pub fn translate(dir: &Path, ns: &str, target: &Target, pkg: &Value) -> Result<String, String> {
    if !target.dependency(
        r#"cfg(all(unix,not(windows),target_os="linux",target_env="gnu"))"#,
        "",
    )? {
        return Err("keyring-store requires GNU/Linux".into());
    }
    let [lib] = array(pkg, "targets")? else {
        return Err("expected only a keyring-store library".into());
    };
    if lib["kind"] != json!(["lib"])
        || lib["name"] != "codex_keyring_store"
        || lib["edition"] != "2024"
        || pkg["features"] != json!({})
        || inside(dir, string(lib, "src_path")?)? != dir.join("src/lib.rs")
        || !dependencies(array(pkg, "dependencies")?)
    {
        return Err("unsupported keyring-store library or dependencies".into());
    }
    for &(name, expected) in SOURCES {
        let path = dir.join("src").join(name);
        if inside(dir, path.to_str().ok_or("non-UTF8 keyring path")?)? != path {
            return Err(format!("unexpected keyring-store module path {name}"));
        }
        let source = fs::read_to_string(path).map_err(|e| e.to_string())?;
        check(target, &source, expected).map_err(|e| format!("{PACKAGE}/{name}: {e}"))?;
    }
    let body = include_str!("keyring.blood");
    if body.trim().is_empty() {
        return Err("missing keyring-store backend".into());
    }
    Ok(format!("namespace {ns}\n\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guards_both_active_keyring_declarations() {
        let dep = |name: &str, req: &str, defaults: bool, features: &[&str]| {
            json!({"name":name, "source":REGISTRY, "req":req, "optional":false,
                   "uses_default_features":defaults, "features":features})
        };
        let entries = [
            dep("tracing", "^0.1.44", true, &[]),
            dep("keyring", "^3.6", false, &["linux-native-async-persistent"]),
            dep("secret-service", "^4", true, &[]),
            dep("keyring", "^3.6", false, &["crypto-rust"]),
        ];
        assert!(dependencies(&entries));
        assert!(!dependencies(&entries[..3]));
        let mut duplicate = entries.clone();
        duplicate[1] = entries[3].clone();
        assert!(!dependencies(&duplicate));
        let mut changed = entries;
        changed[2]["path"] = json!("/tmp/other");
        assert!(!dependencies(&changed));
    }

    #[test]
    fn checks_redaction_mock_and_linux_error_policy() {
        let target = Target::parse(
            "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"\ntarget_env=\"gnu\"",
        )
        .unwrap();
        for &(name, expected) in SOURCES {
            check(&target, expected, expected).unwrap();
            let patterns: &[&str] = match name {
                "lib.rs" => &[
                    "bad_encoding",
                    "guard.remove(account)",
                    "secret_service_read::get_password",
                ],
                "error_kind.rs" => &["WouldBlock", "NotConnected"],
                _ => &["ensure_unlocked", "map_matching_legacy_items"],
            };
            for token in patterns {
                let changed = expected.replace(token, "changed");
                assert!(
                    check(&target, &changed, expected).is_err(),
                    "{name}: {token}"
                );
            }
        }
        let other = Target::parse(
            "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"\ntarget_env=\"musl\"",
        )
        .unwrap();
        assert_eq!(
            translate(Path::new("."), "probe", &other, &Value::Null).unwrap_err(),
            "keyring-store requires GNU/Linux"
        );
    }
}
