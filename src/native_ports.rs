//! Whole-library lowerings for APIs that change representation (e.g. Tokio
//! sockets become owned Blood sockets). Check the complete active source and
//! link each workspace edge by its Cargo path, not by a string match alone.
use super::{links, package_contract as contract, string};
use crate::target::Target;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

#[path = "agent_identity/mod.rs"]
mod agent_identity;
#[path = "aws_auth/mod.rs"]
mod aws_auth;
#[path = "code_mode/mod.rs"]
mod code_mode;
#[path = "code_mode_protocol/mod.rs"]
mod code_mode_protocol;
#[path = "codex_api/mod.rs"]
pub(crate) mod codex_api;
#[path = "codex_execpolicy/mod.rs"]
mod codex_execpolicy;
#[path = "config/mod.rs"]
mod config;
#[path = "exec_server_protocol/mod.rs"]
mod exec_server_protocol;
#[path = "features/mod.rs"]
mod features;
#[path = "file_system/mod.rs"]
mod file_system;
#[path = "git_utils/mod.rs"]
mod git_utils;
#[path = "guardian_context/mod.rs"]
mod guardian_context;
#[path = "history/mod.rs"]
mod history;
#[path = "model_provider_info/mod.rs"]
mod model_provider_info;
#[path = "network_proxy/mod.rs"]
pub(crate) mod network_proxy;
#[path = "otel/mod.rs"]
mod otel;
#[path = "plugin_archive_verification/mod.rs"]
mod plugin_archive_verification;
#[path = "prompts/mod.rs"]
mod prompts;
#[path = "protocol/mod.rs"]
mod protocol;
#[path = "responses_api_proxy/mod.rs"]
mod responses_api_proxy;
#[path = "secrets/mod.rs"]
mod secrets;
#[path = "shell_command/mod.rs"]
mod shell_command;
#[path = "skills/mod.rs"]
mod skills;
#[path = "source_pin.rs"]
mod source_pin;
#[path = "state/mod.rs"]
mod state;
#[path = "tcp_tunnel/mod.rs"]
mod tcp_tunnel;
#[path = "utils_audio/mod.rs"]
mod utils_audio;
#[path = "utils_cli/mod.rs"]
mod utils_cli;
#[path = "v8_poc/mod.rs"]
mod v8_poc;
#[path = "voice_host/mod.rs"]
mod voice_host;
#[path = "workload_identity/mod.rs"]
mod workload_identity;
#[path = "worktree/mod.rs"]
mod worktree;

enum Source {
    Modules(&'static [(&'static str, &'static str)]),
    Pinned(&'static str, &'static str),
}

pub(super) struct Port {
    package: &'static str,
    platform: Platform,
    source: Source,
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
    agent_identity::PORT,
    aws_auth::PORT,
    code_mode::PORT,
    code_mode_protocol::PORT,
    codex_api::PORT,
    codex_execpolicy::PORT,
    config::PORT,
    exec_server_protocol::PORT,
    features::PORT,
    file_system::PORT,
    git_utils::PORT,
    guardian_context::PORT,
    history::PORT,
    responses_api_proxy::PORT,
    secrets::PORT,
    shell_command::PORT,
    skills::PORT,
    state::PORT,
    tcp_tunnel::PORT,
    utils_audio::PORT,
    utils_cli::PORT,
    v8_poc::PORT,
    voice_host::PORT,
    workload_identity::PORT,
    worktree::PORT,
    model_provider_info::PORT,
    network_proxy::PORT,
    otel::PORT,
    plugin_archive_verification::PORT,
    prompts::PORT,
    protocol::PORT,
    Port {
        platform: Platform::Linux,
        package: "codex-websocket-client",
        source: Source::Modules(&[
            ("lib.rs", include_str!("ws_lib.rs.in")),
            ("dialer.rs", include_str!("ws_dialer.rs.in")),
        ]),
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
        source: Source::Modules(&[
            ("lib.rs", include_str!("sandbox_guard.rs.in")),
            ("staging.rs", include_str!("sandbox_staging.rs.in")),
        ]),
        deps: &[("dirs", true, &[])],
        types: &["WindowsSandboxAccountTestGuard"],
        functions: &[],
        code: include_str!("sandbox_guard.blood"),
    },
    Port {
        package: "codex-file-watcher",
        platform: Platform::Linux,
        source: Source::Modules(&[("lib.rs", include_str!("file_watcher_lib.rs.in"))]),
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
        source: Source::Modules(&[
            ("lib.rs", include_str!("file_search_lib.rs.in")),
            ("cli.rs", include_str!("file_search_cli.rs.in")),
            ("snapshot.rs", include_str!("file_search_snapshot.rs.in")),
            ("main.rs", include_str!("file_search_main.rs.in")),
        ]),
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
    Port {
        package: "codex-utils-pty",
        platform: Platform::Linux,
        source: Source::Modules(&[
            ("lib.rs", include_str!("utils_pty_lib.rs.in")),
            ("child.rs", include_str!("utils_pty_child.rs.in")),
            (
                "child_command.rs",
                include_str!("utils_pty_child_command.rs.in"),
            ),
            (
                "child_reaper.rs",
                include_str!("utils_pty_child_reaper.rs.in"),
            ),
            (
                "posix_child.rs",
                include_str!("utils_pty_posix_child.rs.in"),
            ),
            ("linux_fds.rs", include_str!("utils_pty_linux_fds.rs.in")),
            (
                "linux_process_group.rs",
                include_str!("utils_pty_linux_process_group.rs.in"),
            ),
            ("pipe.rs", include_str!("utils_pty_pipe.rs.in")),
            ("process.rs", include_str!("utils_pty_process.rs.in")),
            (
                "process_group.rs",
                include_str!("utils_pty_process_group.rs.in"),
            ),
            ("pty.rs", include_str!("utils_pty_pty.rs.in")),
            (
                "spawn_helper.rs",
                include_str!("utils_pty_spawn_helper.rs.in"),
            ),
            (
                "spawn_helper_main.rs",
                include_str!("utils_pty_spawn_helper_main.rs.in"),
            ),
            ("unix_io.rs", include_str!("utils_pty_unix_io.rs.in")),
        ]),
        deps: &[
            ("anyhow", true, &[]),
            ("portable-pty", true, &[]),
            (
                "tokio",
                true,
                &[
                    "io-util",
                    "macros",
                    "net",
                    "process",
                    "rt-multi-thread",
                    "signal",
                    "sync",
                    "time",
                ],
            ),
            ("libc", true, &[]),
            ("nix", true, &["fs", "user"]),
        ],
        types: &[
            "Child",
            "ChildStdin",
            "Command",
            "DescriptorPolicy",
            "ProcessMode",
            "SpawnFallback",
            "ChildFds",
            "ProcessDriver",
            "ProcessHandle",
            "ProcessSignal",
            "SpawnedProcess",
            "TerminalSize",
        ],
        functions: &[
            ("attach_fds", 2),
            ("conpty_supported", 0),
            ("combine_output_receivers", 2),
            ("spawn_from_driver", 1),
            ("spawn_pipe_process", 6),
            ("spawn_pipe_process_no_stdin", 6),
            ("spawn_pty_process", 7),
            ("init_spawn_helper", 0),
        ],
        code: concat!(
            include_str!("pty_command.blood"),
            include_str!("pty_launch.blood"),
            include_str!("pty_io.blood"),
            include_str!("pty_signals.blood"),
            include_str!("pty_helper.blood"),
            include_str!("pty_process.blood"),
        ),
    },
    Port {
        package: "codex-plugin-host",
        platform: Platform::Linux,
        source: Source::Modules(&[
            ("lib.rs", include_str!("plugin_host_lib.rs.in")),
            ("protocol.rs", include_str!("plugin_host_protocol.rs.in")),
            ("framing.rs", include_str!("plugin_host_framing.rs.in")),
            ("process.rs", include_str!("plugin_host_process.rs.in")),
        ]),
        deps: &[
            ("codex-utils-process", true, &[]),
            ("codex-utils-pty", true, &[]),
            ("futures", false, &["executor", "std"]),
            ("libc", true, &[]),
            ("serde", true, &["rc", "derive"]),
            ("serde_json", true, &[]),
            (
                "tokio",
                true,
                &["io-util", "macros", "process", "rt", "sync", "time"],
            ),
            ("tokio-util", true, &["codec", "compat", "rt"]),
        ],
        types: &[
            "Packet",
            "HostMessage",
            "RuntimeMessage",
            "PluginScriptError",
            "ErrorCode",
            "ReturnMode",
            "PluginProcess",
            "PluginExit",
            "PluginProcessError",
            "Codec",
            "FrameError",
            "PipeError",
            "Stop",
            "LaunchError",
        ],
        functions: &[("codec", 0), ("encode_frame", 1)],
        code: concat!(
            include_str!("plugin_host.blood"),
            include_str!("plugin_host_process.blood"),
            include_str!("plugin_host_helper.blood"),
        ),
    },
    Port {
        package: "codex-realtime-webrtc",
        platform: Platform::Linux,
        source: Source::Modules(&[
            ("lib.rs", include_str!("webrtc_lib.rs.in")),
            ("protocol.rs", include_str!("webrtc_protocol.rs.in")),
            ("helper_exit.rs", include_str!("webrtc_helper_exit.rs.in")),
            (
                "message_reader.rs",
                include_str!("webrtc_message_reader.rs.in"),
            ),
            ("client.rs", include_str!("webrtc_client.rs.in")),
            ("linux_alsa.rs", include_str!("webrtc_linux_alsa.rs.in")),
            ("voice_call.rs", include_str!("webrtc_voice_call.rs.in")),
            ("session.rs", include_str!("webrtc_session.rs.in")),
        ]),
        deps: &[
            ("anyhow", true, &[]),
            ("codex-build-info", true, &[]),
            ("codex-install-context", true, &[]),
            ("codex-utils-pty", true, &[]),
            ("futures", false, &["std"]),
            ("serde", true, &["rc", "derive"]),
            ("serde_json", true, &[]),
            (
                "tokio",
                true,
                &["macros", "rt-multi-thread", "sync", "time"],
            ),
            ("tracing", true, &[]),
        ],
        types: &[
            "AudioControls",
            "AudioState",
            "AudioDevice",
            "AudioDeviceKind",
            "AudioDeviceSelection",
            "SessionDescription",
            "CallBootstrap",
            "Message",
            "HelperExitStage",
            "ConnectionError",
            "VoiceHost",
            "RealtimeWebrtcSession",
            "RealtimeWebrtcSessionHandle",
            "StartedRealtimeWebrtcSession",
            "VoiceCall",
            "VoiceError",
            "ChannelNumber",
            "UnixPath",
            "Abort",
            "SessionDriver",
            "MessageReader",
        ],
        functions: &[
            ("encode_frame", 1),
            ("decode_frame", 1),
            ("read_message", 1),
            ("open_voice_lock", 1),
            ("runtime_environment", 0),
        ],
        code: concat!(
            include_str!("webrtc.blood"),
            include_str!("webrtc_frame.blood"),
            include_str!("webrtc_client.blood"),
            include_str!("webrtc_voice.blood"),
            include_str!("webrtc_session.blood"),
        ),
    },
];

pub(super) fn find(package: &str) -> Option<&'static Port> {
    PORTS.iter().find(|p| p.package == package)
}

impl Port {
    // Native code may expose CARGO_PKG_VERSION (e.g. the provider
    // version header); Cargo.toml alone doesn't pin workspace inheritance.
    pub(super) fn check_version(&self, package: &Value) -> Result<(), String> {
        if let Source::Pinned(version, _) = self.source
            && string(package, "version")? != version
        {
            return Err(format!(
                "{} requires package version {version}",
                self.package
            ));
        }
        Ok(())
    }

    pub(super) fn binary(
        &self,
        dir: &Path,
        source: &Path,
        unit: &Value,
        own: Option<&links::Library>,
        ns: &str,
    ) -> Result<String, String> {
        let lib = own.ok_or("missing binary's library")?;
        if self.package == "codex-plugin-host"
            && lib.name == "codex_plugin_host"
            && string(unit, "name")? == "codex-plugin-test-helper"
            && source == dir.join(PLUGIN_FIXTURE)
        {
            return Ok(plugin_entry(ns, &lib.namespace));
        }
        // The library source contract includes the CLI options and main.rs.
        // Refuse a changed path, additional helper or renamed entry point.
        if self.package == "codex-execpolicy"
            && lib.name == "codex_execpolicy"
            && string(unit, "name")? == self.package
            && source == dir.join("src/main.rs")
        {
            return Ok(binary_entry(ns, &lib.namespace, "execpolicy_main"));
        }
        if self.package == "codex-responses-api-proxy"
            && lib.name == "codex_responses_api_proxy"
            && string(unit, "name")? == self.package
            && source == dir.join("src/main.rs")
        {
            return Ok(http_binary_entry(ns, &lib.namespace, "proxy_main"));
        }
        if self.package == "codex-network-proxy"
            && lib.name == "codex_network_proxy"
            && string(unit, "name")? == self.package
            && source == dir.join("src/main.rs")
        {
            return Ok(network_proxy_binary_entry(
                ns,
                &lib.namespace,
                "network_proxy_main",
            ));
        }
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
        root: &Path,
        source: &Path,
        target: &Target,
        ns: &str,
        entries: &[Value],
        libs: &BTreeMap<String, links::Library>,
    ) -> Result<String, String> {
        let reference = self.platform.reference(target)?;
        let modules = match self.source {
            Source::Pinned(_, manifest)
                if source == root.join("src/lib.rs") || source == root.join("src/main.rs") =>
            {
                source_pin::check(root, manifest)?;
                &[][..]
            }
            Source::Modules(files) if source.file_name().is_some_and(|s| s == files[0].0) => files,
            _ => return Err(format!("unexpected {} source root", self.package)),
        };
        if self.package == "codex-plugin-host" {
            contract::check(
                source
                    .parent()
                    .and_then(Path::parent)
                    .ok_or("missing plugin root")?,
                &reference,
                &[(PLUGIN_FIXTURE, include_str!("plugin_host_fixture.rs.in"))],
            )?;
        }
        if self.package == "codex-utils-pty"
            && !target.dependency(
                r#"cfg(all(target_env = "gnu", target_pointer_width = "64", target_endian = "little", any(target_arch = "x86_64", target_arch = "aarch64")))"#,
                "",
            )?
        {
            return Err("the native PTY requires 64-bit little-endian GNU/Linux x86-64 or AArch64".into());
        }
        let deps = if matches!(self.platform, Platform::WindowsTestHelper)
            && !target.dependency("cfg(windows)", "")?
        {
            &[][..]
        } else {
            self.deps
        };
        if matches!(self.source, Source::Pinned(_, _)) {
            contract::pinned_dependencies(entries, deps)?;
        } else {
            contract::dependencies(entries, deps)?;
        }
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
                modules,
            )?;
        }
        contract::check(
            source.parent().ok_or("missing library root")?,
            &reference,
            modules,
        )?;
        let mut code = self.code.replace("@SELF@", ns);
        for dep in entries.iter().filter(|d| d["path"].is_string()) {
            let name = string(dep, "name")?;
            if (self.package == network_proxy::PACKAGE || self.package == codex_api::PACKAGE)
                && name == "codex-utils-rustls-provider"
            {
                continue;
            }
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

const PLUGIN_FIXTURE: &str = "tests/fixtures/plugin_process.rs";

fn plugin_entry(ns: &str, library: &str) -> String {
    let service = "codex_packages.p_codex_utils_pty.Linux";
    let call = format!("{library}.fixture_main(std.os.args())?");
    let (entry, extra, body) = if ns == "program" {
        (
            "main",
            String::new(),
            format!("provide {{ {service} }} {{ {call} }}"),
        )
    } else {
        ("run_cli", format!(", {service}"), call)
    };
    format!(
        "namespace {ns}\n\npub fn {entry}() -> u8 needs {{ std.sys.Env, std.sys.Fs, std.sys.Process, std.sys.Stdio, std.sys.Clock, std.sys.Unix{extra} }} fails {{ std.sys.IoError }} {{\n    {body}\n}}\n"
    )
}

fn network_proxy_binary_entry(ns: &str, library: &str, function: &str) -> String {
    let call = format!("{library}.{function}(std.os.args())?");
    let entry = if ns == "program" { "main" } else { "run_cli" };
    format!(
        "namespace {ns}\n\npub fn {entry}() -> u8 needs {{ std.sys.Clock, std.sys.Env, std.sys.Fs, std.sys.Net, std.sys.Random, std.sys.Stdio }} fails {{ std.sys.IoError }} {{\n    {call}\n}}\n"
    )
}

fn http_binary_entry(ns: &str, library: &str, function: &str) -> String {
    let call = format!("{library}.{function}(std.os.args())?");
    let (entry, service, body) = if ns == "program" {
        (
            "main",
            "",
            format!(
                "provide {{ http.DnsLookup, http.Client.Reactor(http.ClientReactorConfig {{ allow_http: false, allow_private_ips: false }}) }} {{ {call} }}"
            ),
        )
    } else {
        ("run_cli", ", http.Client", call)
    };
    format!(
        "namespace {ns}\n\npub fn {entry}() -> u8 needs {{ std.sys.Clock, std.sys.Env, std.sys.Fs, std.sys.Net, std.sys.Process, std.sys.Stdio{service} }} fails {{ std.sys.IoError }} {{\n    {body}\n}}\n"
    )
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
    fn plugin_fixture_borrows_the_workspace_process_driver() {
        let binary = plugin_entry("program", "app_library");
        let workspace = plugin_entry("codex_packages.bin", "lib");
        assert!(binary.contains("provide { codex_packages.p_codex_utils_pty.Linux }"));
        assert!(binary.contains("app_library.fixture_main(std.os.args())?"));
        assert!(workspace.contains("std.sys.Unix, codex_packages.p_codex_utils_pty.Linux"));
        assert!(!workspace.contains("provide"));
    }

    #[test]
    fn pty_ffi_grants_are_exact() {
        let checked: Vec<String> = serde_json::from_str(include_str!("pty_symbols.json")).unwrap();
        let declared: std::collections::BTreeSet<_> = include_str!("pty_command.blood")
            .lines()
            .filter_map(|line| line.trim().strip_prefix("fn "))
            .filter_map(|line| line.split_once(" = \""))
            .map(|(_, name)| name.trim_end_matches('"').to_owned())
            .collect();
        assert_eq!(declared.len(), checked.len());
        assert_eq!(declared, checked.into_iter().collect());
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
            let Source::Modules(modules) = port.source else {
                let Source::Pinned(version, files) = port.source else {
                    unreachable!()
                };
                assert!(
                    files.contains("  src/lib.rs\n") || files.contains("  src/main.rs\n")
                );
                assert!(
                    port.check_version(&serde_json::json!({"version":version}))
                        .is_ok()
                );
                assert!(
                    port.check_version(&serde_json::json!({"version":"drift"}))
                        .is_err()
                );
                assert!(files.contains("  Cargo.toml\n"));
                continue;
            };
            for &(name, model) in modules {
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
