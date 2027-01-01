//! Whole-library lowerings for APIs that change representation (e.g. Tokio
//! sockets become owned Blood sockets). Check the complete active source and
//! link each workspace edge by its Cargo path, not by a string match alone.
use super::{links, package_contract as contract, string};
use crate::target::Target;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

pub(super) struct Port {
    package: &'static str,
    modules: &'static [(&'static str, &'static str)],
    deps: &'static [(&'static str, bool, &'static [&'static str])],
    pub types: &'static [&'static str],
    pub functions: &'static [(&'static str, usize)],
    code: &'static str,
}

const PORTS: &[Port] = &[Port {
    package: "codex-websocket-client",
    modules: &[
        ("lib.rs", include_str!("ws_lib.rs.in")),
        ("dialer.rs", include_str!("ws_dialer.rs.in")),
    ],
    deps: &[
        ("codex-http-client", true, &[]),
        ("futures", false, &[]),
        ("rustls", false, &["aws_lc_rs", "std"]),
        ("tokio", true, &["net", "rt", "time"]),
        ("tokio-rustls", true, &[]),
        (
            "tokio-tungstenite",
            true,
            &["proxy", "rustls-tls-native-roots"],
        ),
        ("tracing", true, &[]),
        ("url", true, &[]),
    ],
    types: &[
        "WebSocketConnector",
        "WebSocketConnection",
        "WebSocketTlsMode",
    ],
    functions: &[("network_policy_denial", 1)],
    code: concat!(
        include_str!("ws_client.blood"),
        include_str!("ws_dialer.blood"),
        include_str!("ws_socket.blood"),
    ),
}];

pub(super) fn find(package: &str) -> Option<&'static Port> {
    PORTS.iter().find(|p| p.package == package)
}

impl Port {
    pub(super) fn translate(
        &self,
        source: &Path,
        target: &Target,
        ns: &str,
        entries: &[Value],
        libs: &BTreeMap<String, links::Library>,
    ) -> Result<String, String> {
        if source.file_name().is_none_or(|s| s != self.modules[0].0) {
            return Err(format!("unexpected {} source root", self.package));
        }
        contract::dependencies(entries, self.deps)?;
        contract::check(
            source.parent().ok_or("missing library root")?,
            target,
            self.modules,
        )?;
        let mut code = self.code.replace("@SELF@", ns);
        for dep in entries.iter().filter(|d| d["path"].is_string()) {
            let name = string(dep, "name")?;
            let lib = libs
                .get(string(dep, "path")?)
                .filter(|lib| lib.name == name.replace('-', "_"))
                .ok_or_else(|| format!("missing linked {name}"))?;
            let marker = format!("@{name}@");
            if !code.contains(&marker) {
                return Err(format!("missing {name} reference in {}", self.package));
            }
            code = code.replace(&marker, &lib.namespace);
        }
        Ok(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cargo::provider_services::check;

    #[test]
    fn checked_port_sources_reject_drift() {
        let target = Target::parse(
            "target_arch=\"x86_64\"\ntarget_os=\"linux\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        let mut packages = std::collections::BTreeSet::new();
        for port in PORTS {
            assert!(packages.insert(port.package));
            assert!(port.code.starts_with("namespace @SELF@\n"));
            for &(name, model) in port.modules {
                check(&target, model, model).unwrap();
                let changed = format!("{model}\nconst DRIFT: bool = true;");
                assert!(
                    check(&target, &changed, model).is_err(),
                    "{} {name}",
                    port.package
                );
            }
        }
    }
}
