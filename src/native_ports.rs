//! Whole-library lowerings for APIs that change representation (e.g. Tokio
//! sockets become owned Blood sockets). Check the complete active source and
//! link each workspace edge by its Cargo path, not by a string match alone.
use super::{links, package_contract as contract, string};
use crate::target::Target;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

pub(super) struct Port {
    package: &'static str,
    platform: Platform,
    modules: &'static [(&'static str, &'static str)],
    deps: &'static [(&'static str, bool, &'static [&'static str])],
    pub types: &'static [&'static str],
    pub functions: &'static [(&'static str, usize)],
    code: &'static str,
}

#[derive(Clone, Copy)]
enum Platform {
    Linux,
    WindowsTestHelper,
}

impl Platform {
    fn reference(self, target: &Target) -> Result<Target, String> {
        match self {
            Self::Linux => {
                if !target.dependency("cfg(target_os = \"linux\")", "")? {
                    return Err("this lowering requires Linux".into());
                }
                Ok(target.clone())
            }
            // This crate is empty on Unix. Even there, validate its entire
            // Windows implementation before emitting the portable guard.
            Self::WindowsTestHelper => Target::parse(
                "windows\ntarget_arch=\"x86_64\"\ntarget_os=\"windows\"\ntarget_pointer_width=\"64\"",
            ),
        }
    }
}

const PORTS: &[Port] = &[
    Port {
        platform: Platform::Linux,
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
    },
    Port {
        package: "codex-windows-sandbox-test-support",
        platform: Platform::WindowsTestHelper,
        modules: &[
            ("lib.rs", include_str!("sandbox_guard.rs.in")),
            ("staging.rs", include_str!("sandbox_staging.rs.in")),
        ],
        deps: &[("dirs", true, &[])],
        types: &["WindowsSandboxAccountTestGuard"],
        functions: &[],
        code: include_str!("sandbox_guard.blood"),
    },
    Port {
        package: "codex-file-watcher",
        platform: Platform::Linux,
        modules: &[("lib.rs", include_str!("file_watcher_lib.rs.in"))],
        deps: &[
            ("notify", true, &[]),
            ("tokio", true, &["macros", "rt", "sync", "time"]),
            ("tracing", true, &["log"]),
        ],
        types: &[
            "FileWatcher",
            "FileWatcherEvent",
            "WatchPath",
            "Receiver",
            "ThrottledWatchReceiver",
            "DebouncedWatchReceiver",
            "FileWatcherSubscriber",
            "WatchRegistration",
        ],
        functions: &[],
        code: include_str!("file_watcher.blood"),
    },
    Port {
        package: "codex-file-search",
        platform: Platform::Linux,
        modules: &[
            ("lib.rs", include_str!("file_search_lib.rs.in")),
            ("cli.rs", include_str!("file_search_cli.rs.in")),
            ("snapshot.rs", include_str!("file_search_snapshot.rs.in")),
            ("main.rs", include_str!("file_search_main.rs.in")),
        ],
        deps: &[
            ("anyhow", true, &[]),
            ("clap", true, &["derive"]),
            ("crossbeam-channel", true, &[]),
            ("ignore", true, &[]),
            ("nucleo", true, &[]),
            ("serde", true, &["rc", "derive"]),
            ("serde_json", true, &[]),
            ("tokio", true, &["full"]),
            ("unicode-segmentation", true, &[]),
        ],
        types: &[
            "FileMatch",
            "MatchType",
            "FileSearchResults",
            "FileSearchSnapshot",
            "IndexUnit",
            "FileSearchOptions",
            "FileSearchSession",
            "SessionReporter",
            "Reporter",
            "Cli",
        ],
        functions: &[
            ("file_name_from_path", 1),
            ("cmp_by_score_desc_then_path_asc", 2),
            ("run", 4),
            ("create_session", 4),
            ("run_main", 2),
        ],
        code: concat!(
            include_str!("file_search.blood"),
            include_str!("search_match.blood"),
            include_str!("search_glob.blood"),
            include_str!("search_walk.blood"),
            include_str!("search_session.blood"),
            include_str!("search_cli.blood"),
            include_str!("search_chars.blood"),
        ),
    },
];

pub(super) fn find(package: &str) -> Option<&'static Port> {
    PORTS.iter().find(|p| p.package == package)
}

impl Port {
    pub(super) fn binary(
        &self,
        dir: &Path,
        source: &Path,
        unit: &Value,
        own: Option<&links::Library>,
        ns: &str,
    ) -> Result<String, String> {
        let lib = own.ok_or("missing binary's library")?;
        // The library source contract includes the CLI options and main.rs.
        // Refuse a changed path, additional helper or renamed entry point.
        if self.package != "codex-file-search"
            || lib.name != "codex_file_search"
            || string(unit, "name")? != self.package
            || source != dir.join("src/main.rs")
        {
            return Err(format!("unexpected {} binary", self.package));
        }
        Ok(binary_entry(ns, &lib.namespace, "search_main"))
    }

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
        let reference = self.platform.reference(target)?;
        let deps = if matches!(self.platform, Platform::WindowsTestHelper)
            && !target.dependency("cfg(windows)", "")?
        {
            &[][..]
        } else {
            self.deps
        };
        contract::dependencies(entries, deps)?;
        for dep in entries {
            if dep["name"] == "nucleo"
                && dep["source"]
                    != "git+https://github.com/helix-editor/nucleo.git?rev=4253de9faabb4e5c6d81d946a5e35a90f87347ee"
            {
                return Err(
                    "search matcher revision changed; verify its Unicode and scoring rules".into(),
                );
            }
        }
        if matches!(self.platform, Platform::WindowsTestHelper) {
            contract::check(
                source.parent().ok_or("missing library root")?,
                target,
                self.modules,
            )?;
        }
        contract::check(
            source.parent().ok_or("missing library root")?,
            &reference,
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

// Only the executable root can install the pool. In workspace output
// run_cli is an ordinary library operation and borrows the caller's Tasks.
fn binary_entry(ns: &str, library: &str, function: &str) -> String {
    let call = format!("{library}.{function}(std.os.args())?");
    let (entry, service, body) = if ns == "program" {
        (
            "main",
            "",
            format!("provide {{ std.tasks.PoolTasks }} {{ {call} }}"),
        )
    } else {
        ("run_cli", ", std.tasks.Tasks", call)
    };
    format!(
        "namespace {ns}\n\npub fn {entry}() -> u8 needs {{ std.sys.Env, std.sys.Fs, std.sys.Process, std.sys.Stdio{service} }} fails {{ std.sys.IoError }} {{\n    {body}\n}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cargo::provider_services::check;

    #[test]
    fn executable_and_workspace_borrow_different_task_scopes() {
        let entry = binary_entry("program", "lib", "run");
        assert!(entry.contains("fn main()"));
        assert!(entry.contains("provide { std.tasks.PoolTasks }"));
        let workspace = binary_entry("codex_packages.bin", "lib", "run");
        assert!(workspace.contains("fn run_cli()"));
        assert!(workspace.contains("std.tasks.Tasks"));
        assert!(!workspace.contains("provide"));
        for code in [entry, workspace] {
            assert!(code.contains("lib.run(std.os.args())?"));
        }
    }

    #[test]
    fn checked_port_sources_reject_drift() {
        let target = Target::parse(
            "target_arch=\"x86_64\"\ntarget_os=\"linux\"\ntarget_pointer_width=\"64\"",
        )
        .unwrap();
        let mut packages = std::collections::BTreeSet::new();
        for port in PORTS {
            let target = port.platform.reference(&target).unwrap();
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
