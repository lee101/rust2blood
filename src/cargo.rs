//! Cargo discovers the actual package roots. Only wholly supported production
//! packages can emit code. Never emit a successful subset of a selected package.
#[path = "agent_graph.rs"]
mod agent_graph;
#[path = "approval.rs"]
mod approval;
#[path = "build_script.rs"]
mod build_script;
pub use build_script::Link;
#[path = "bwrap.rs"]
pub(crate) mod bwrap;
#[path = "build_info.rs"]
mod build_info;
#[path = "cargo_bin.rs"]
mod cargo_bin;
#[path = "content_support.rs"]
mod content_support;
#[path = "instructions.rs"]
mod instructions;
#[path = "context_ids.rs"]
mod context_ids;
#[path = "provider_services.rs"]
mod provider_services;
#[path = "package_contract.rs"]
mod package_contract;
#[path = "http_package.rs"]
mod http_package;
#[path = "client_package.rs"]
mod client_package;
#[path = "native_ports.rs"]
mod native_ports;
#[path = "websocket_auth.rs"]
mod websocket_auth;
#[path = "execpolicy/mod.rs"]
mod execpolicy;
#[path = "experimental.rs"]
pub mod experimental;
#[path = "fragments.rs"]
mod fragments;
#[path = "git_discovery.rs"]
mod git_discovery;
#[path = "headers_helper.rs"]
mod headers_helper;
#[path = "install.rs"]
mod install;
#[path = "keyring.rs"]
mod keyring;
#[path = "cargo_links.rs"]
mod links;
#[path = "lmstudio.rs"]
mod lmstudio;
#[path = "memories_read.rs"]
mod memories_read;
#[path = "message_history.rs"]
mod message_history;
#[path = "milestones.rs"]
mod milestones;
#[path = "ollama.rs"]
mod ollama;
#[path = "oss_http.rs"]
mod oss_http;
#[path = "output.rs"]
mod output;
#[path = "plugin.rs"]
mod plugin;
#[path = "plugins.rs"]
mod plugins;
#[path = "process_hardening.rs"]
mod process_hardening;
#[path = "prompt_image.rs"]
mod prompt_image;
#[path = "mermaid.rs"]
mod mermaid;
#[path = "sandbox_summary.rs"]
mod sandbox_summary;
#[path = "sleep_inhibitor.rs"]
mod sleep_inhibitor;
#[path = "cargo_modules.rs"]
mod selected_modules;
#[path = "trace_bridge.rs"]
mod trace_bridge;
#[path = "uds.rs"]
mod uds;
#[path = "user_input.rs"]
mod user_input;
#[path = "verification.rs"]
mod verification;
use serde_json::Value;
use std::collections::BTreeMap;
use std::{collections::BTreeSet, fs, path::Path, process::Command};

fn string<'a>(v: &'a Value, field: &str) -> Result<&'a str, String> {
    v[field]
        .as_str()
        .ok_or_else(|| format!("missing metadata field {field}"))
}
fn array<'a>(v: &'a Value, field: &str) -> Result<&'a [Value], String> {
    v[field]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("missing array {field}"))
}
pub(super) fn inside(root: &Path, src: &str) -> Result<std::path::PathBuf, String> {
    let path = Path::new(src).canonicalize().map_err(|e| e.to_string())?;
    if !path.starts_with(root) || !path.is_file() {
        return Err("target outside package".into());
    }
    Ok(path)
}
struct Context<'a> {
    members: &'a [&'a Value],
    libs: &'a BTreeMap<String, links::Library>,
    target_env: Option<&'a build_script::TargetEnv<'a>>,
    provider: Option<crate::provider::Backend>,
    effects: &'a mut rust2blood::Effects,
    unit: &'a Value,
    backend: &'a mut links::Backend,
    types: &'a mut BTreeMap<String, String>,
    items: &'a mut links::Items,
    own: Option<&'a links::Library>,
}
fn translate(
    root: &Path,
    pkg: &Value,
    namespace: &str,
    target: &crate::target::Target,
    binding: Option<&crate::chartable::Binding>,
    context: Context<'_>,
    exports: &mut BTreeMap<String, usize>,
) -> Result<String, String> {
    let Context {
        members,
        libs,
        target_env,
        provider,
        effects,
        unit: lib,
        backend,
        types,
        items,
        own,
    } = context;
    if let Some(backend) = provider
        && pkg["name"] == crate::provider::PACKAGE
    {
        let code = crate::provider::library(root, pkg, namespace, target, exports, backend)?;
        effects
            .provider
            .extend(exports.keys().map(|name| format!("{namespace}.{name}")));
        return Ok(code);
    }
    let manifest = inside(root, string(pkg, "manifest_path")?)?;
    let dir = manifest.parent().ok_or("missing package directory")?;
    let program = lib["kind"][0] == "bin";
    let deps = array(pkg, "dependencies")?
        .iter()
        .filter(|dep| dep["kind"] != "dev")
        .map(|dep| string(dep, "name"))
        .collect::<Result<BTreeSet<_>, _>>()?;
    let schema_wrappers = deps.len() == 2 && deps.contains("schemars") && deps.contains("serde");
    let json_toml = deps.len() == 2 && deps.contains("serde_json") && deps.contains("toml");
    let raw_json = deps.len() == 2
        && deps.contains("serde")
        && deps.contains("serde_json")
        && !program
        && crate::json_equality::accepts(array(pkg, "dependencies")?);
    let paths = !program
        && deps == BTreeSet::from(["dirs", "dunce", "schemars", "serde", "ts-rs"])
        && crate::paths::accepts(array(pkg, "dependencies")?);
    let path_utils = if !program
        && deps == BTreeSet::from(["codex-utils-absolute-path", "dunce", "libc", "tempfile"])
    {
        let entries = array(pkg, "dependencies")?;
        entries
            .iter()
            .find(|d| d["name"] == "codex-utils-absolute-path")
            .and_then(|d| d["path"].as_str())
            .and_then(|path| libs.get(path))
            .filter(|lib| {
                lib.backend == links::Backend::AbsolutePaths
                    && lib.name == "codex_utils_absolute_path"
                    && crate::path_utils::accepts(entries)
            })
    } else {
        None
    };
    let home = if !program && deps == BTreeSet::from(["dirs", "codex-utils-absolute-path"]) {
        let deps = array(pkg, "dependencies")?;
        let path = deps
            .iter()
            .find(|d| d["name"] == "codex-utils-absolute-path");
        path.filter(|d| {
            d["rename"].is_null()
                && d["kind"].is_null()
                && d["optional"] == false
                && d["features"].as_array().is_some_and(Vec::is_empty)
        })
        .and_then(|d| d["path"].as_str())
        .and_then(|p| libs.get(p))
        .filter(|lib| {
            lib.backend == links::Backend::AbsolutePaths
                && lib.name == "codex_utils_absolute_path"
                && crate::home::accepts(deps)
        })
    } else {
        None
    };
    let install = if !program
        && deps
            == BTreeSet::from([
                "codex-utils-absolute-path",
                "codex-utils-home-dir",
                "serde",
                "serde_json",
                "semver",
            ]) {
        install::bindings(array(pkg, "dependencies")?, libs)
    } else {
        None
    };
    let info = if !program
        && deps == BTreeSet::from(["codex-install-context", "semver", "serde", "sha2"])
    {
        build_info::bindings(array(pkg, "dependencies")?, libs)
    } else {
        None
    };
    let text_utils = !program
        && deps == BTreeSet::from(["regex-lite", "serde", "serde_json"])
        && crate::text_utils::accepts(array(pkg, "dependencies")?);
    let serde_only = deps.len() == 1 && deps.contains("serde");
    if let Some(map) = binding
        && (deps.len() != 1 || !deps.contains(map.dependency))
    {
        return Err("character dependency mismatch".into());
    }
    let models = !program
        && deps == BTreeSet::from(["serde", "serde_json", "serde_with"])
        && crate::openapi::accepts(array(pkg, "dependencies")?);
    let model_ids = !program && crate::model_id::accepts(array(pkg, "dependencies")?);
    let pair = if !program && deps == BTreeSet::from(["codex-utils-model-facing-id"]) {
        array(pkg, "dependencies")?
            .iter()
            .find(|d| d["name"] == "codex-utils-model-facing-id" && d["rename"].is_null())
            .and_then(|d| d["path"].as_str())
            .and_then(|p| libs.get(p))
            .filter(|l| {
                l.backend == links::Backend::ModelIds && l.name == "codex_utils_model_facing_id"
            })
    } else {
        None
    };
    let entries = array(pkg, "dependencies")?;
    if pkg["name"] == http_package::PACKAGE {
        if program {
            return http_package::binary(root, lib, own, namespace);
        }
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = http_package::translate(root, target, pkg, &source, namespace)?;
        *backend = links::Backend::Http;
        http_package::symbols(namespace, types, items, exports);
        return Ok(code);
    }
    if !program && pkg["name"] == trace_bridge::PACKAGE {
        let code = trace_bridge::translate(dir, pkg, namespace, target, entries)?;
        types.insert("TraceWebSocket".into(), format!("{namespace}.TraceWebSocket"));
        return Ok(code);
    }
    if !program && pkg["name"] == client_package::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let http = client_package::dependency(entries, libs)?;
        let code = client_package::translate(&source, target, namespace, http, types, items)?;
        *backend = links::Backend::Client;
        exports.insert("is_azure_provider_name".into(), 1);
        return Ok(code);
    }
    if let Some(port) = native_ports::find(string(pkg, "name")?) {
        port.check_version(pkg)?;
        let source = inside(dir, string(lib, "src_path")?)?;
        if program && own.is_some() {
            return port.binary(dir, &source, lib, own, namespace);
        }
        let code = port.translate(dir, &source, target, namespace, entries, libs)?;
        for &name in port.types {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        for &(name, arity) in port.functions {
            exports.insert(name.into(), arity);
        }
        return Ok(code);
    }
    if !program && pkg["name"] == message_history::PACKAGE {
        let code = message_history::translate(root, namespace, target, pkg, members)?;
        for name in [
            "HistoryConfig",
            "HistoryMetadata",
            "HistoryEntry",
            "HistoryBatch",
            "HistoryBatchCursor",
            "HistoryBatchEntry",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        for (name, arity) in [
            ("append_entry", 3),
            ("lookup", 3),
            ("lookup_batch", 3),
            ("history_metadata", 1),
        ] {
            exports.insert(name.into(), arity);
        }
        return Ok(code);
    }
    if !program && pkg["name"] == keyring::PACKAGE {
        let code = keyring::translate(dir, namespace, target, pkg)?;
        for name in ["KeyringStore", "DefaultKeyringStore", "CredentialStoreError"] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        types.insert(
            "tests::MockKeyringStore".into(),
            format!("{namespace}.MockKeyringStore"),
        );
        return Ok(code);
    }
    if !program && pkg["name"] == ollama::PACKAGE {
        let code = ollama::translate(root, namespace, target, pkg, members)?;
        for name in [
            "OllamaClient",
            "PullEvent",
            "PullProgressReporter",
            "CliProgressReporter",
            "TuiProgressReporter",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        exports.insert("ensure_oss_ready".into(), 2);
        exports.insert("ensure_responses_supported".into(), 1);
        items.insert(
            "DEFAULT_OSS_MODEL".into(),
            (format!("{namespace}.default_oss_model"), None),
        );
        return Ok(code);
    }
    if !program && pkg["name"] == lmstudio::PACKAGE {
        let code = lmstudio::translate(root, namespace, target, pkg, members)?;
        for name in [
            "LMStudioClient",
            "Request",
            "Response",
            "Error",
            "ErrorKind",
            "HttpTransport",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        exports.insert("ensure_oss_ready".into(), 2);
        items.insert(
            "DEFAULT_OSS_MODEL".into(),
            (format!("{namespace}.default_oss_model"), None),
        );
        return Ok(code);
    }
    if !program && pkg["name"] == plugin::PACKAGE {
        let (code, common) = plugin::translate(root, namespace, target, pkg, members, libs)?;
        types.insert("AppConnectorId".into(), "str".into());
        for name in ["PluginId", "PluginIdError"] {
            types.insert(name.into(), format!("{common}.{name}"));
        }
        for name in [
            "AppDeclaration",
            "PluginCapabilitySummary",
            "PluginHookSource",
            "ExecutorPluginHookSource",
            "PluginTelemetryMetadata",
            "LoadedPlugin",
            "PluginLoadOutcome",
            "PluginResourceLocator",
            "ResolvedPlugin",
            "ResolvedPluginError",
            "ResolvedPluginLocation",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        for name in [
            "PluginManifest",
            "PluginManifestPaths",
            "PluginManifestMcpServers",
            "PluginManifestHooks",
            "PluginManifestInterface",
        ] {
            types.insert(format!("manifest::{name}"), format!("{namespace}.{name}"));
        }
        for (name, arity) in [
            ("bundled_hook_app_connector_id", 4),
            ("is_allowlisted_bundled_cleanup_hook", 5),
            ("app_connector_ids_from_declarations", 1),
            ("prompt_safe_plugin_description", 1),
            ("validate_plugin_segment", 2),
        ] {
            exports.insert(name.into(), arity);
        }
        for name in ["TOOL_MENTION_SIGIL", "PLUGIN_TEXT_MENTION_SIGIL"] {
            items.insert(
                format!("mention_syntax::{name}"),
                (format!("{namespace}.{name}"), None),
            );
        }
        return Ok(code);
    }
    if !program && pkg["name"] == user_input::PACKAGE {
        let code = user_input::translate(root, namespace, target, pkg, members, libs)?;
        for name in [
            "UserInput",
            "Reference",
            "MediaError",
            "ResponseInputItem",
            "UserInputMapping",
            "LocalImagePreparation",
            "ResolvedUserInput",
            "EnvironmentAccess",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        for name in [
            "audio_mime_for_path",
            "snapshot_local_user_input",
            "from_client",
        ] {
            exports.insert(name.into(), 1);
        }
        for name in ["render_json", "resolve_in_executor", "into_message"] {
            exports.insert(name.into(), 2);
        }
        return Ok(code);
    }
    if !program && pkg["name"] == git_discovery::PACKAGE {
        let code = git_discovery::translate(root, namespace, target, pkg, members, libs)?;
        types.insert(
            "GitRootDiscovery".into(),
            format!("{namespace}.GitRootDiscovery"),
        );
        return Ok(code);
    }
    if !program && pkg["name"] == verification::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = verification::translate(&source, namespace, target, entries)?;
        for name in [
            "UserVerificationBiometricType",
            "UserVerificationKeyCreation",
            "UserVerificationKeyDeletion",
            "UserVerificationKeyInfo",
            "UserVerificationProof",
            "UserVerificationRequest",
            "UserVerificationStatus",
            "UserVerificationCancellationReason",
            "UserVerificationError",
            "UserVerificationFailureReason",
            "UserVerificationUnavailableReason",
            "UserVerificationKeyNamespace",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        types.insert(
            "UserVerificationRequestGuard".into(),
            format!("{namespace}.UserVerificationRequestGuard<{namespace}.AlwaysActive>"),
        );
        exports.insert("platform_supported".into(), 0);
        exports.insert("device_supported".into(), 0);
        exports.insert("platform_provider".into(), 1);
        return Ok(code);
    }
    if !program && pkg["name"] == agent_graph::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = agent_graph::translate(root, &source, namespace, target, pkg, members)?;
        for name in [
            "LocalAgentGraphStore",
            "ThreadSpawnEdgeStatus",
            "AgentGraphStoreError",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        return Ok(code);
    }
    if !program && pkg["name"] == "codex-mermaid" {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = mermaid::translate(&source, namespace, entries)?;
        for name in ["RenderError", "Role", "Span"] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        exports.insert("render".into(), 2);
        exports.insert("render_spans".into(), 2);
        return Ok(code);
    }
    if !program && pkg["name"] == prompt_image::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = prompt_image::translate(&source, namespace, entries, libs)?;
        *backend = links::Backend::PromptImage;
        for name in [
            "PromptImageMode",
            "PromptImageDecoder",
            "PromptImageResizeLimits",
            "EncodedImage",
            "ImageProcessingError",
            "ImageCache",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        exports.insert("data_url_from_bytes".into(), 2);
        for name in [
            "image_dimensions",
            "encoded_dimensions",
            "parse_base64_image_data_url",
        ] {
            exports.insert(name.into(), 1);
        }
        return Ok(code);
    }
    if !program && pkg["name"] == websocket_auth::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = websocket_auth::translate(&source, namespace, target, entries, libs)?;
        for name in [
            "WebsocketAuthArgs",
            "WebsocketAuthCliMode",
            "WebsocketAuthSettings",
            "WebsocketAuthConfig",
            "WebsocketCapabilityTokenSource",
            "WebsocketAuthPolicy",
            "WebsocketAuthError",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        exports.insert("is_unauthenticated_non_loopback_listener".into(), 2);
        return Ok(code);
    }
    if !program && pkg["name"] == execpolicy::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = execpolicy::translate(&source, namespace, target, entries, libs)?;
        for name in [
            "Decision",
            "Error",
            "TextPosition",
            "TextRange",
            "ErrorLocation",
            "Evaluation",
            "MatchOptions",
            "Policy",
            "RequirementsExecPolicy",
            "NetworkRuleProtocol",
            "NetworkRule",
            "PatternToken",
            "PrefixPattern",
            "PrefixRule",
            "Rule",
            "RuleMatch",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        for name in [
            "executable_lookup_key",
            "executable_path_lookup_key",
            "normalize_network_rule_host",
        ] {
            exports.insert(name.into(), 1);
        }
        return Ok(code);
    }
    if !program && pkg["name"] == headers_helper::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = headers_helper::translate(root, &source, namespace, target, entries, libs)?;
        for name in ["HeaderMap", "HeaderValue", "HelperError"] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        for name in ["shell_command", "executable_command", "run"] {
            exports.insert(name.into(), 1);
        }
        return Ok(code);
    }
    if !program && pkg["name"] == experimental::PACKAGE {
        if lib["kind"][0] != "proc-macro" || binding.is_some() {
            return Err("expected ExperimentalApi proc macro".into());
        }
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = experimental::translate(&source, namespace, entries)?;
        for name in ["ExperimentalApi", "ExperimentalField", "Mark"] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        exports.insert("derive_experimental_api".into(), 1);
        return Ok(code);
    }
    if !program && pkg["name"] == plugins::PACKAGE {
        *backend = links::Backend::PluginUtils;
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = plugins::translate(root, pkg, &source, namespace, entries, libs)?;
        for name in [
            "PluginIdentity",
            "PluginMetadata",
            "PluginIndex",
            "PluginPriority",
            "PluginSkillRoot",
            "SkillDiscoveryMode",
            "AgentPluginSchemaStatus",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        for name in [
            "agent_plugin_schema_status",
            "sanitize_name",
            "sanitize_slug",
        ] {
            exports.insert(name.into(), 1);
        }
        return Ok(code);
    }
    if !program && pkg["name"] == cargo_bin::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = cargo_bin::translate(&source, target, namespace, entries)?;
        exports.insert("runfiles_available".into(), 0);
        effects
            .env
            .insert(format!("{namespace}.runfiles_available"));
        for name in ["CargoBinError", "Runfiles", "BuildContext"] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        return Ok(code);
    }
    if !program && pkg["name"] == uds::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = uds::translate(&source, target, namespace, entries)?;
        for name in ["UnixListener", "UnixStream"] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        return Ok(code);
    }
    if !program && pkg["name"] == process_hardening::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = process_hardening::translate(&source, target, namespace, entries)?;
        for name in ["EnvPair", "HardeningPlatform"] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        for name in [
            "pre_main_hardening",
            "pre_main_hardening_macos",
            "pre_main_hardening_linux",
            "pre_main_hardening_bsd",
            "pre_main_hardening_windows",
            "disable_process_dumping",
        ] {
            exports.insert(name.into(), 0);
        }
        return Ok(code);
    }
    if !program && pkg["name"] == sleep_inhibitor::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = sleep_inhibitor::translate(&source, target, namespace, entries)?;
        for name in ["SleepPlatform", "SleepInhibitor"] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        return Ok(code);
    }
    if !program && pkg["name"] == sandbox_summary::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = sandbox_summary::translate(pkg, &source, target, namespace, entries, libs)?;
        for name in [
            "NetworkSandboxPolicy",
            "FileSystemAccessMode",
            "FileSystemSpecialPath",
            "FileSystemPath",
            "FileSystemSandboxEntry",
            "FileSystemSandboxPolicy",
            "PermissionProfile",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        for name in [
            "summarize_permission_profile",
            "summarize_permission_profile_category",
        ] {
            exports.insert(name.into(), 3);
        }
        return Ok(code);
    }
    if !program && provider_services::supports(pkg) {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = provider_services::translate(pkg, &source, target, namespace, entries)?;
        let names: &[&str] = if pkg["name"] == provider_services::RESPONSE {
            for name in [
                "extract_response_debug_context",
                "extract_response_debug_context_from_headers",
                "extract_response_debug_context_from_api_error",
                "telemetry_transport_error_message",
                "telemetry_api_error_message",
            ] {
                exports.insert(name.into(), 1);
            }
            &["ApiError", "TransportError", "ResponseDebugContext", "CodexHeaderMap", "Header"]
        } else if pkg["name"] == provider_services::ATTRIBUTION {
            exports.insert("install".into(), 0);
            &["Extension", "Policy", "Previous", "Section", "Fragment", "Settings",
              "Runtime", "Registry", "Prewarm", "Resolver"]
        } else if pkg["name"] == provider_services::BOARD_HOST {
            exports.insert("install_agent_message_board".into(), 0);
            exports.insert("delete_agent_message_boards".into(), 1);
            exports.insert("local_board_host".into(), 1);
            &["LocalBoardHost", "BoardConfig", "BoardBackend", "Connection", "PostPreview",
              "NotificationDelivery", "HostError", "Actor", "BoardRuntime", "BoardRegistry",
              "Communication", "BoardFactory"]
        } else if pkg["name"] == provider_services::COPY_FILE {
            exports.insert("install".into(), 0);
            &["CopyFileTool", "CopyFileArgs", "CopyEndpoints", "CopyError", "IoKind", "Registry"]
        } else if pkg["name"] == provider_services::OSS {
            exports.insert("get_default_model_for_oss_provider".into(), 1);
            &["ProviderInfo", "ErrorKind", "ProviderError", "ProviderSetup"]
        } else {
            &["AppDeclaration", "PluginAppProviderError", "PluginFiles"]
        };
        for &name in names {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        return Ok(code);
    }
    if !program && pkg["name"] == memories_read::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = memories_read::translate(pkg, &source, target, namespace, entries, libs)?;
        for name in [
            "MemoryCitationEntry",
            "MemoryCitation",
            "MemoryVersion",
            "MemoriesUsageKind",
            "MemoryUsageItem",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        for name in [
            "memory_root",
            "build_memory_tool_developer_instructions",
            "parse_memory_citation",
            "thread_ids_from_memory_citation",
            "classify_memory_path",
            "memories_usage_from_command",
        ] {
            exports.insert(name.into(), 1);
        }
        return Ok(code);
    }
    if !program && pkg["name"] == instructions::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = instructions::translate(root, pkg, &source, namespace, entries, libs)?;
        let name = "CodexHomeUserInstructionsProvider";
        types.insert(name.into(), format!("{namespace}.{name}"));
        return Ok(code);
    }
    if !program && pkg["name"] == content_support::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        return content_support::translate(pkg, &source, namespace, entries, libs);
    }
    if !program && pkg["name"] == fragments::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = fragments::translate(root, pkg, &source, namespace, entries, libs)?;
        for name in [
            "AnsweredQuestion",
            "RecapPrompt",
            "SideConversationPolicy",
            "RenderedFragment",
            "AnnotatedContent",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        exports.insert("side_conversation_boundary".into(), 0);
        return Ok(code);
    }
    if !program && pkg["name"] == output::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = output::translate(root, pkg, &source, namespace, entries, libs)?;
        for name in ["OutputBoundary", "ErrorContextBudget", "TruncationPolicy"] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        for name in [
            "approx_bytes_for_tokens",
            "approx_token_count",
            "approx_tokens_from_byte_count",
            "approx_tokens_from_byte_count_i64",
            "with_serialization_allowance",
        ] {
            exports.insert(name.into(), 1);
        }
        for name in ["truncate_text", "formatted_truncate_text"] {
            exports.insert(name.into(), 2);
        }
        return Ok(code);
    }
    if !program && pkg["name"] == approval::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = approval::translate(root, pkg, &source, namespace, entries)?;
        exports.insert("builtin_approval_presets".into(), 0);
        exports.insert(
            "builtin_permission_profile_for_active_permission_profile".into(),
            1,
        );
        for name in [
            "ApprovalPreset",
            "ActivePermissionProfile",
            "PermissionProfile",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        return Ok(code);
    }
    if !program && pkg["name"] == milestones::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        return milestones::translate(root, pkg, &source, namespace, entries);
    }
    if !program && pkg["name"] == context_ids::PACKAGE {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = context_ids::translate(root, &source, namespace, entries)?;
        *backend = links::Backend::ContextIds;
        for name in ["ThreadContextIds", "RequestIds"] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        return Ok(code);
    }
    if !program && pkg["name"] == "codex-thread-context-ids-test-support" {
        let source = inside(dir, string(lib, "src_path")?)?;
        let code = context_ids::support(&source, namespace, entries, libs)?;
        exports.insert("thread_context_ids".into(), 0);
        return Ok(code);
    }
    let plugins = !program && crate::plugin_common::accepts(entries);
    let uri = !program && crate::path_links::accepts(entries);
    let extension_items = !program && crate::extensions::accepts(entries);
    let attachments = !program
        && deps == BTreeSet::from(["serde", "tracing"])
        && crate::attachments::accepts(entries);
    let cache = !program
        && deps == BTreeSet::from(["lru", "sha1", "tokio"])
        && crate::cache::accepts(entries);
    let atom = !program
        && deps == BTreeSet::from(["schemars", "serde", "string_cache", "ts-rs"])
        && crate::cached_str::accepts(entries);
    let async_utils = !program
        && deps == BTreeSet::from(["rand", "tokio", "tokio-util"])
        && crate::async_utils::accepts(entries);
    let terminal = !program
        && deps == BTreeSet::from(["supports-color", "tracing"])
        && crate::terminal::accepts(entries);
    let ansi = !program
        && deps == BTreeSet::from(["ansi-to-tui", "ratatui", "tracing"])
        && crate::ansi::accepts(entries);
    let diagnostics = !program
        && deps == BTreeSet::from(["libc"])
        && crate::diagnostics::accepts(entries)
        && pkg["name"] == "codex-diagnostics";
    let linked = !uri
        && !diagnostics
        && !ansi
        && !plugins
        && !terminal
        && !async_utils
        && !atom
        && !cache
        && !attachments
        && !extension_items
        && !deps.is_empty()
        && !model_ids
        && !models
        && !serde_only
        && !schema_wrappers
        && !json_toml
        && path_utils.is_none()
        && home.is_none()
        && install.is_none()
        && info.is_none()
        && !paths
        && !text_utils
        && !raw_json
        && binding.is_none();
    if program && binding.is_some() {
        return Err("character binding requires library".into());
    }
    let resolved = if linked || program {
        links::resolve(pkg, libs, own)?
    } else {
        links::Resolved::default()
    };
    let mut imports = resolved.functions;
    let source = inside(dir, string(lib, "src_path")?)?;
    let mut file = syn::parse_file(&fs::read_to_string(&source).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if lib["kind"][0] == "proc-macro" {
        if !deps.is_empty() || binding.is_some() {
            return Err("unsupported macro dependencies".into());
        }
        return Ok(crate::derives::Derives::parse(&file, namespace)?.emit());
    }
    if !program
        && file
            .items
            .iter()
            .all(|item| matches!(item, syn::Item::Const(c) if matches!(&*c.expr,syn::Expr::Macro(m) if m.mac.path.is_ident("include_str"))))
    {
        let code=crate::resources::translate(dir, &source, namespace)?;
        selected_modules::constants(&file,namespace,items,&code,true)?;
        return Ok(code);
    }
    target.resolve(&mut file)?;
    if diagnostics {
        return crate::diagnostics::translate(file, namespace, target);
    }
    if ansi {
        let code = crate::ansi::translate(file, namespace, exports)?;
        effects
            .stdio
            .insert(format!("{namespace}.ansi_escape_line"));
        return Ok(code);
    }
    if terminal {
        let child = source.with_file_name("color.rs");
        let path = inside(dir, child.to_str().ok_or("invalid module path")?)?;
        let color = fs::read_to_string(path).map_err(|e| e.to_string())?;
        if !target.dependency("cfg(unix)", "")? {
            return Err("terminal detection requires a Unix target".into());
        }
        let code = crate::terminal::translate(file, &color, namespace, types, exports)?;
        effects
            .env
            .extend(exports.keys().map(|name| format!("{namespace}.{name}")));
        effects.stdio.extend(
            ["stdout_color_level", "terminal_color_level"]
                .map(|name| format!("{namespace}.{name}")),
        );
        return Ok(code);
    }
    if async_utils {
        let child = source.with_file_name("backoff.rs");
        let path = inside(dir, child.to_str().ok_or("invalid module path")?)?;
        let backoff = fs::read_to_string(path).map_err(|e| e.to_string())?;
        return crate::async_utils::translate(file, &backoff, namespace, types, exports);
    }
    if atom {
        return crate::cached_str::translate(file, namespace, types);
    }
    if cache {
        *backend = links::Backend::Cache;
        return crate::cache::translate(file, namespace, types, exports);
    }
    if attachments {
        return crate::attachments::translate(file, namespace, types);
    }
    if uri || extension_items || plugins {
        let dependency = |name: &str, kind| {
            entries
                .iter()
                .find(|d| d["name"] == name && d["kind"].is_null())
                .and_then(|d| d["path"].as_str())
                .and_then(|p| libs.get(p))
                .filter(|l| l.backend == kind && l.name == name.replace('-', "_"))
                .ok_or_else(|| format!("invalid path dependency {name}"))
        };
        if plugins {
            *backend = links::Backend::PluginCommon;
            let abs = dependency("codex-utils-absolute-path", links::Backend::AbsolutePaths)?;
            let path = dependency("codex-utils-path", links::Backend::PathUtils)?;
            return crate::plugin_common::translate(
                file,
                &source,
                target,
                namespace,
                &abs.namespace,
                &path.namespace,
                types,
            );
        }
        if extension_items {
            dependency("codex-utils-absolute-path", links::Backend::AbsolutePaths)?;
            let paths = dependency("codex-utils-path-uri", links::Backend::PathUris)?;
            return crate::extensions::translate(&source, namespace, &paths.namespace, types);
        }
        *backend = links::Backend::PathUris;
        let ids = dependency("codex-utils-model-facing-id", links::Backend::ModelIds)?;
        let abs = dependency("codex-utils-absolute-path", links::Backend::AbsolutePaths)?;
        if source.file_name().and_then(|n| n.to_str()) != Some("lib.rs") {
            return Err("unexpected path module root".into());
        }
        let code = crate::path_links::package(
            source.parent().ok_or("missing path source")?,
            namespace,
            &ids.namespace,
            &abs.namespace,
        )?;
        for name in [
            "PathUri",
            "PathConvention",
            "Platform",
            "LegacyAppPathString",
            "RegisteredPath",
            "EnvironmentPathUri",
            "EnvironmentFileOwner",
            "PathUriParseError",
        ] {
            types.insert(name.into(), format!("{namespace}.{name}"));
        }
        exports.insert("is_windows_device_name".into(), 1);
        exports.insert("parse_environment_path".into(), 1);
        return Ok(code);
    }
    for item in &file.items {
        if let syn::Item::Fn(f) = item
            && matches!(f.vis, syn::Visibility::Public(_))
            && f.sig.generics.params.is_empty()
            && f.sig.unsafety.is_none()
            && f.sig.asyncness.is_none()
        {
            exports.insert(f.sig.ident.to_string(), f.sig.inputs.len());
        }
    }
    if let Some((paths, home)) = install {
        *backend = links::Backend::Install;
        return install::translate(file, target, namespace, paths, home);
    }
    if let Some(install) = info {
        return build_info::translate(file, namespace, install, target_env);
    }
    if let Some(dependency) = path_utils {
        *backend = links::Backend::PathUtils;
        return crate::path_utils::translate(
            &source,
            dir,
            target,
            namespace,
            &dependency.namespace,
        );
    }
    if let Some(dependency) = home {
        *backend = links::Backend::Home;
        return crate::home::translate(file, target, namespace, &dependency.namespace);
    }
    if paths {
        *backend = links::Backend::AbsolutePaths;
        return crate::paths::translate(file, &source, dir, target, namespace);
    }
    if text_utils {
        return crate::text_utils::translate(file, &source, dir, target, namespace, exports);
    }
    if model_ids {
        *backend = links::Backend::ModelIds;
        return crate::model_id::translate(file, &source, dir, target, namespace, types);
    }
    if let Some(dep) = pair {
        return crate::model_id::pair(file, namespace, &dep.namespace, types);
    }
    if models {
        return crate::openapi::translate(file, &source, dir, target, namespace, types);
    }
    let flat = !file.items.iter().any(|i| matches!(i, syn::Item::Mod(_)));
    let public = links::public_names(&file);
    if file.items.iter().any(|i| matches!(i, syn::Item::Mod(_))) {
        file = crate::modules::join(
            file,
            &source,
            dir,
            target,
            string(lib, "edition")?,
            &resolved.types,
        )?;
    }
    if !program
        && deps.is_empty()
        && binding.is_none()
        && file
            .items
            .iter()
            .any(|item| matches!(item, syn::Item::Struct(s) if s.ident == "CriticalPath"))
        && file
            .items
            .iter()
            .any(|item| matches!(item, syn::Item::Struct(s) if s.ident == "ReviewExecution"))
    {
        links::export_types(&file, namespace, &public, &resolved.types, types);
        return crate::critical_path::translate(file, namespace);
    }
    if !program
        && linked
        && deps.len() == 1
        && !resolved.types.is_empty()
        && file
            .items
            .iter()
            .any(|item| matches!(item, syn::Item::Struct(s) if s.ident == "DirectToolTimings"))
    {
        links::export_types(&file, namespace, &public, &resolved.types, types);
        return crate::tool_timing::translate(file, namespace, &resolved.types);
    }
    if let Some(env) = target_env {
        env.expand(&mut file);
    }
    if file.items.iter().any(
        |item| matches!(item,syn::Item::Const(c) if !matches!(c.vis,syn::Visibility::Inherited)),
    ) {
        if program || !flat || binding.is_some() || (!linked && !deps.is_empty()) {
            return Err("exported constant needs binding".into());
        }
        links::bind(&mut file, &mut imports, resolved.constants)?;
        let code = rust2blood::translate_effects(&file, namespace, &imports, false, effects)?;
        selected_modules::constants(&file, namespace, items, &code, false)?;
        if items.is_empty() && exports.is_empty() {
            return Err("no public constants or functions".into());
        }
        return Ok(code);
    }
    if program {
        exports.clear();
        links::bind(&mut file, &mut imports, resolved.constants)?;
        return rust2blood::translate_effects(&file, namespace, &imports, true, effects);
    }
    if linked {
        links::bind(&mut file, &mut imports, resolved.constants)?;
        if exports.is_empty() {
            return Err("no public library functions".into());
        }
        return rust2blood::translate_effects(&file, namespace, &imports, false, effects);
    }
    if let Some(map) = binding {
        let mut code =
            rust2blood::translate_with_char_binding(&file, namespace, Some(map.function))?;
        code.push_str(&crate::chartable::emit(map.function, map.table)?);
        return Ok(code);
    }
    if raw_json {
        return crate::json_equality::translate(&file, namespace);
    }
    if json_toml {
        return crate::values::translate(&file, namespace);
    }
    if schema_wrappers {
        if file.items.iter().any(|item| {
            matches!(item, syn::Item::Struct(s) if matches!(s.fields, syn::Fields::Named(_)))
        }) {
            return crate::schema_records::translate(&file, namespace);
        }
        return crate::transparent::translate(&file, namespace);
    }
    if serde_only {
        return crate::newtype::translate(&file, namespace);
    }
    if file
        .items
        .iter()
        .any(|i| matches!(i,syn::Item::Struct(s) if s.generics.const_params().next().is_some()))
    {
        return crate::bytebuf::translate(&file, namespace);
    }
    if file.items.iter().any(|i|matches!(i,syn::Item::Use(u) if quote::ToTokens::to_token_stream(u).to_string().replace(' ',"")=="usestd::collections::BTreeSet;")) {
        return crate::ordered::translate(&file,namespace);
    }
    crate::display::normalize(&mut file)?;
    let code = rust2blood::translate_module(&file, namespace)?;
    if !code.contains("pub fn ") {
        return Err("no library functions".into());
    }
    Ok(code)
}
#[derive(Clone, Copy)]
enum Selection<'a> {
    Library,
    All,
    Executable(Option<&'a str>),
}

struct Package<'a> {
    root: &'a Path,
    members: &'a [&'a Value],
    target: &'a crate::target::Target,
    libs: &'a BTreeMap<String, links::Library>,
    target_env: Option<&'a build_script::TargetEnv<'a>>,
    provider: Option<crate::provider::Backend>,
    binding: Option<&'a crate::chartable::Binding<'a>>,
}

impl Package<'_> {
    fn compile(
        &self,
        pkg: &Value,
        ns: &str,
        selection: Selection<'_>,
        effects: &mut rust2blood::Effects,
    ) -> Result<(String, Option<links::Library>), String> {
        if pkg["name"] == bwrap::PACKAGE {
            if self.binding.is_some() {
                return Err("unexpected character binding for bwrap".into());
            }
            return Ok((bwrap::translate(self.root, pkg, self.target, ns, selection)?, None));
        }
        let mut library = None;
        let mut bins = Vec::new();
        for unit in array(pkg, "targets")? {
            let [kind] = array(unit, "kind")? else {
                return Err("multiple target kinds".into());
            };
            match kind.as_str().ok_or("target kind")? {
                "test" | "example" | "bench" => (),
                "custom-build" if native_ports::find(string(pkg, "name")?).is_some() => (),
                "lib" | "proc-macro" if library.is_none() => library = Some(unit),
                "bin" => bins.push(unit),
                other => return Err(format!("unsupported target {other}")),
            }
        }
        match selection {
            Selection::Library => {
                if library.is_some() || native_ports::find(string(pkg, "name")?).is_none() {
                    bins.clear();
                }
            }
            Selection::All => (),
            Selection::Executable(requested) => {
                if let Some(name) = requested.or_else(|| pkg["default_run"].as_str()) {
                    bins.retain(|unit| unit["name"] == name);
                    if bins.is_empty() {
                        return Err(format!("unknown binary {name}"));
                    }
                }
                if bins.len() != 1 {
                    return Err("expected one binary or a Cargo default-run".into());
                }
            }
        }
        if library.is_none() && bins.is_empty() {
            return Err("missing production target".into());
        }
        if !bins.is_empty()
            && (self.binding.is_some() || library.is_some_and(|u| u["kind"][0] == "proc-macro"))
        {
            return Err("unsupported binary companion binding".into());
        }
        let mut code = String::new();
        let mut own = None;
        if let Some(unit) = library {
            let library_ns = if matches!(selection, Selection::Executable(_)) {
                "app_library"
            } else {
                ns
            };
            let mut exports = BTreeMap::new();
            let mut items = links::Items::new();
            let mut types = BTreeMap::new();
            let mut backend = links::Backend::Generic;
            code = translate(
                self.root,
                pkg,
                library_ns,
                self.target,
                self.binding,
                Context {
                    members: self.members,
                    libs: self.libs,
                    target_env: self.target_env,
                    provider: self.provider,
                    effects,
                    unit,
                    own: None,
                    backend: &mut backend,
                    types: &mut types,
                    items: &mut items,
                },
                &mut exports,
            )
            .map_err(|e| {
                if bins.is_empty() {
                    e
                } else {
                    format!("library: {e}")
                }
            })?;
            own = Some(links::Library {
                content_protocol: if pkg["name"] == fragments::PACKAGE {
                    Some(content_support::protocol_path(pkg, array(pkg, "dependencies")?)?.into())
                } else {
                    None
                },
                name: string(unit, "name")?.into(),
                namespace: library_ns.into(),
                exports,
                items,
                types,
                backend,
            });
        }
        let separate = matches!(selection, Selection::All) && (library.is_some() || bins.len() > 1);
        let mut seen = BTreeSet::new();
        for unit in bins {
            let name = string(unit, "name")?;
            if unit["required-features"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
            {
                return Err(format!("binary {name}: unresolved binary features"));
            }
            let binary_ns = if separate {
                format!("{ns}.bin_{}", name.replace('-', "_"))
            } else {
                ns.to_owned()
            };
            if !binary_ns.split('.').all(super::ident) || !seen.insert(binary_ns.clone()) {
                return Err(format!("invalid or duplicate binary namespace {binary_ns}"));
            }
            let bin = translate(
                self.root,
                pkg,
                &binary_ns,
                self.target,
                None,
                Context {
                    members: self.members,
                    libs: self.libs,
                    target_env: self.target_env,
                    provider: self.provider,
                    effects,
                    unit,
                    own: own.as_ref(),
                    backend: &mut links::Backend::Generic,
                    types: &mut BTreeMap::new(),
                    items: &mut links::Items::new(),
                },
                &mut BTreeMap::new(),
            )
            .map_err(|e| format!("binary {name}: {e}"))?;
            if !code.is_empty() {
                code.push('\n')
            }
            code.push_str(&bin);
        }
        Ok((code, own))
    }
}

pub fn run(
    root: &Path,
    selected: Option<(&str, &str)>,
    binding: Option<crate::chartable::Binding>,
    provider: Option<crate::provider::Backend>,
) -> Result<String, String> {
    run_inner(
        root,
        selected,
        binding,
        Selection::All,
        provider,
        None,
        None,
    )
    .map(|p| p.source)
}
/// Compile every selected library and its active path dependencies exactly once.
/// No partial graph is returned on failure, even if earlier roots compiled.
pub fn libraries(root: &Path, names: &[String]) -> Result<String, String> {
    run_inner(
        root,
        None,
        None,
        Selection::Library,
        None,
        Some(names),
        None,
    )
    .map(|p| p.source)
}

pub struct Output {
    pub uses_provider: bool,
    pub uses_http: bool,
    pub uses_pty: bool,
    pub source: String,
    pub link: Link,
}

pub fn program(
    root: &Path,
    name: &str,
    binary: Option<&str>,
    modules: Option<(&str, &str)>,
    provider: Option<crate::provider::Backend>,
    binding: Option<crate::chartable::Binding>,
) -> Result<Output, String> {
    run_inner(
        root,
        Some((name, "program")),
        binding,
        Selection::Executable(binary),
        provider,
        None,
        modules,
    )
}
fn run_inner(
    root: &Path,
    selected: Option<(&str, &str)>,
    binding: Option<crate::chartable::Binding>,
    selection: Selection<'_>,
    provider: Option<crate::provider::Backend>,
    roots: Option<&[String]>,
    modules: Option<(&str, &str)>,
) -> Result<Output, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let config = Command::new("rustc")
        .args(["--print", "cfg", "-C", "opt-level=3"])
        .output()
        .map_err(|e| e.to_string())?;
    if !config.status.success() {
        return Err(String::from_utf8_lossy(&config.stderr).into_owned());
    }
    let target = crate::target::Target::parse(
        std::str::from_utf8(&config.stdout).map_err(|e| e.to_string())?,
    )?;
    let metadata = Command::new("cargo")
        .args([
            "metadata",
            "--locked",
            "--offline",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(root.join("Cargo.toml"))
        .output()
        .map_err(|e| e.to_string())?;
    if !metadata.status.success() {
        return Err(String::from_utf8_lossy(&metadata.stderr).into_owned());
    }
    let mut value: Value = serde_json::from_slice(&metadata.stdout).map_err(|e| e.to_string())?;
    if Path::new(string(&value, "workspace_root")?)
        .canonicalize()
        .map_err(|e| e.to_string())?
        != root
    {
        return Err("expected workspace root".into());
    }
    let host = Command::new("rustc")
        .args(["--print", "host-tuple"])
        .output()
        .map_err(|e| e.to_string())?;
    let triple = std::str::from_utf8(&host.stdout)
        .map_err(|e| e.to_string())?
        .trim();
    if !host.status.success() || triple.is_empty() {
        return Err("unable to identify rustc host".into());
    }
    // Filter before ordering. An unavailable Windows-only library must not
    // prevent translation of a selected Unix target. Do not resolve features
    // here: optional dependencies still require an explicit binding.
    for pkg in value["packages"].as_array_mut().ok_or("missing packages")? {
        let deps = pkg["dependencies"]
            .as_array_mut()
            .ok_or("missing dependencies")?;
        let mut active = Vec::with_capacity(deps.len());
        for mut dep in deps.drain(..) {
            if dep["kind"] == "dev" {
                continue;
            }
            if !dep["target"].is_null() {
                if !target.dependency(string(&dep, "target")?, triple)? {
                    continue;
                }
                dep["target"] = Value::Null;
            }
            active.push(dep);
        }
        *deps = active;
    }
    let members = array(&value, "workspace_members")?;
    let mut packages = array(&value, "packages")?
        .iter()
        .filter(|p| members.contains(&p["id"]))
        .collect::<Vec<_>>();
    if packages.is_empty() || packages.len() != members.len() {
        return Err("incomplete workspace metadata".into());
    }
    if let Some(map) = &binding
        && !packages.iter().any(|p| p["name"] == map.package)
    {
        return Err("unknown character binding package".into());
    }
    packages.sort_by_key(|p| p["name"].as_str());
    let mut output = String::new();
    let mut namespaces = BTreeSet::new();
    let mut libs = BTreeMap::new();
    let mut effects = rust2blood::Effects::default();
    let strict = selected.is_some() || roots.is_some();
    let mut graph = Vec::new();
    let ordered = if let Some(names) = roots {
        let mut seen = BTreeSet::new();
        let mut ordered = Vec::new();
        for name in names {
            for pkg in links::order(&packages, Some(name), None)? {
                if seen.insert(string(pkg, "id")?) {
                    ordered.push(pkg);
                }
            }
        }
        ordered
    } else {
        links::order(&packages, selected.map(|s| s.0), modules.map(|m| m.0))?
    };
    if let Some((dep, _)) = modules
        && (!matches!(selection, Selection::Executable(_))
            || selected.is_none_or(|(s, _)| s == dep)
            || dep == crate::provider::PACKAGE
            || binding.as_ref().is_some_and(|b| b.package == dep)
            || ordered.iter().filter(|p| p["name"] == dep).count() != 1)
    {
        return Err("module selection needs one unbound executable dependency".into());
    }
    let uses_provider = ordered
        .iter()
        .any(|p| p["name"] == crate::provider::PACKAGE);
    let uses_http = ordered.iter().any(|p| p["name"] == http_package::PACKAGE);
    let uses_pty = ordered.iter().any(|p| p["name"] == "codex-utils-pty");
    let provider = match provider {
        Some(crate::provider::Backend::Standalone) if !uses_provider => None,
        Some(_) if !uses_provider => {
            return Err("rustls binding is outside selected dependencies".into());
        }
        other => other,
    };
    if provider.is_some()
        && binding
            .as_ref()
            .is_some_and(|map| map.package == crate::provider::PACKAGE)
    {
        return Err("conflicting bindings for rustls provider".into());
    }
    if matches!(selection, Selection::Executable(_))
        && binding
            .as_ref()
            .is_some_and(|map| !ordered.iter().any(|p| p["name"] == map.package))
    {
        return Err("character binding is outside executable dependencies".into());
    }
    let mut link = Link::Normal;
    for pkg in ordered {
        let name = string(pkg, "name")?;
        let projection = modules.filter(|(dep, _)| *dep == name);
        if projection.is_some()
            && array(pkg, "targets")?
                .iter()
                .any(|t| t["kind"][0] == "custom-build")
        {
            return Err(format!("{name}: module linking rejects build scripts"));
        }
        let mut target_env = None;
        let mut filtered;
        let pkg = if name == bwrap::PACKAGE {
            // Keep both units for the combined launcher/build-script contract.
            if selected.is_some_and(|(s, _)| s == name)
                && matches!(selection, Selection::Executable(_))
            {
                link = Link::Bubblewrap;
            }
            pkg
        } else if native_ports::find(name).is_none()
            && let Some(script) = array(pkg, "targets")?
                .iter()
                .find(|t| t["kind"][0] == "custom-build")
        {
            let mut check = || -> Result<(), String> {
                let manifest = inside(&root, string(pkg, "manifest_path")?)?;
                let dir = manifest.parent().ok_or("missing manifest directory")?;
                let path = inside(dir, string(script, "src_path")?)?;
                let source = fs::read_to_string(path).map_err(|e| e.to_string())?;
                target_env = build_script::TargetEnv::parse(&source, triple);
                if target_env.is_some() {
                    return Ok(());
                }
                let directive = build_script::directive(&source, &target)?;
                if directive == Link::MacObjC {
                    if selected.is_some_and(|(s, _)| s != name) {
                        // Cargo does not apply rustc-link-arg to an rlib dependency.
                        return Ok(());
                    }
                    if !matches!(selection, Selection::Executable(_)) {
                        return Err(
                            "active -ObjC linker directive requires rust2blood build".into()
                        );
                    }
                    link = directive;
                }
                Ok(())
            };
            if let Err(reason) = check() {
                if strict {
                    return Err(format!("{name}: {reason}"));
                }
                eprintln!(
                    "unsupported\t{name}\t{}",
                    reason.replace(['\r', '\n', '\t'], " ")
                );
                continue;
            }
            filtered = pkg.clone();
            filtered["targets"]
                .as_array_mut()
                .ok_or("invalid targets")?
                .retain(|t| t != script);
            &filtered
        } else {
            pkg
        };
        let active = binding.as_ref().filter(|b| b.package == name);
        let ns = match selected {
            _ if roots.is_some() => name.replace('-', "_"),
            Some((selector, ns)) if name == selector => ns.to_owned(),
            _ => format!("codex_packages.p_{}", name.replace('-', "_")),
        };
        if !ns.split('.').all(super::ident) || !namespaces.insert(ns.clone()) {
            return Err(format!("invalid or duplicate namespace {ns}"));
        }
        let mode = if selected.is_some_and(|(s, _)| s != name) {
            Selection::Library
        } else {
            selection
        };
        let package = Package {
            root: &root,
            members: &packages,
            target: &target,
            libs: &libs,
            target_env: target_env.as_ref(),
            provider,
            binding: active,
        };
        let mut staged_effects = effects.clone();
        let compiled = if let Some((_, names)) = projection {
            eprintln!("rust2blood: executable links only {name} modules {names}");
            selected_modules::compile(&root, pkg, &ns, &target, names)
        } else {
            package.compile(pkg, &ns, mode, &mut staged_effects)
        };
        match compiled {
            Ok((code, library)) => {
                effects = staged_effects;
                let dir = Path::new(string(pkg, "manifest_path")?)
                    .parent()
                    .ok_or("missing package directory")?
                    .to_str()
                    .ok_or("non UTF-8 path")?;
                if roots.is_some() {
                    let mut deps = BTreeSet::new();
                    if name == content_support::PACKAGE {
                        deps.insert(
                            content_support::namespace(pkg, array(pkg, "dependencies")?, &libs)?
                                .to_owned(),
                        );
                    }
                    for dep in array(pkg, "dependencies")? {
                        if agent_graph::bound(pkg, dep)
                            || git_discovery::bound(pkg, dep)
                            || message_history::bound(pkg, dep)
                            || oss_http::bound(pkg, dep)
                            || plugin::bound(pkg, dep)
                            || user_input::bound(pkg, dep)
                            || provider_services::bound(pkg, dep)
                            || http_package::bound(pkg, dep)
                            || native_ports::network_proxy::bound(pkg, dep)
                            || native_ports::codex_api::bound(pkg, dep)
                            || context_ids::inline_protocol(pkg, dep)
                            || headers_helper::group_dep(pkg, dep)
                        {
                            continue;
                        }
                        if let Some(path) = dep["path"].as_str() {
                            let lib: &links::Library =
                                libs.get(path).ok_or("missing translated path dependency")?;
                            deps.insert(lib.namespace.clone());
                        }
                    }
                    graph.push(serde_json::json!({"package":name, "namespace":ns, "dependencies":deps, "source":code}));
                } else if selected.is_none() {
                    eprintln!("candidate\t{name}\t{ns}");
                }
                if let Some(lib) = library {
                    libs.insert(dir.to_owned(), lib);
                }
                if roots.is_some() {
                    continue;
                }
                output.push_str(&code);
                if selected.is_none_or(|(selector, _)| selector != name) {
                    output.push('\n');
                }
            }
            Err(e) if strict => {
                if let Some(rest) = e.strip_prefix("library: ") {
                    return Err(format!("{name} library: {rest}"));
                }
                return Err(format!("{name}: {e}"));
            }
            Err(e) => eprintln!(
                "unsupported\t{name}\t{}",
                e.replace(['\r', '\n', '\t'], " ")
            ),
        }
    }

    if roots.is_some() {
        output = serde_json::to_string(&graph).map_err(|e| e.to_string())?;
    }
    Ok(Output {
        uses_provider,
        uses_http,
        uses_pty,
        source: output,
        link,
    })
}
