use std::{fs, path::Path, process::Command};

#[test]
#[cfg(unix)]
fn graph_projection_is_checked_in_both_library_and_workspace_modes() {
    let root = std::env::temp_dir().join(format!("r2b-agent-graph-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let put = |path: &str, text: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    put(
        "Cargo.toml",
        "[workspace]\nresolver='3'\nmembers=['graph','state','protocol','provider']\n",
    );
    let manifests = [
        (
            "graph",
            "codex-agent-graph-store",
            r#"
codex-protocol = { path = "../protocol" }
codex-state = { path = "../state" }
serde = { version = "1", features = ["rc", "derive"] }
thiserror = "2.0.17"
"#,
        ),
        (
            "state",
            "codex-state",
            r#"
codex-protocol = { path = "../protocol" }
codex-utils-rustls-provider = { path = "../provider" }
strum = { version = "0.27.2", features = ["derive"] }
sqlx = { version = "=0.9.1", default-features = false, features = ["chrono","json","migrate","runtime-tokio","tls-rustls","sqlite-bundled","time","uuid"] }
"#,
        ),
        (
            "protocol",
            "codex-protocol",
            r#"uuid = { version = "1", features = ["serde","v7","v4"] }"#,
        ),
        ("provider", "codex-utils-rustls-provider", ""),
    ];
    for (dir, name, deps) in manifests {
        put(
            &format!("{dir}/Cargo.toml"),
            &format!(
                "[package]\nname='{name}'\nversion='0.1.0'\nedition='2024'\n[dependencies]\n{deps}\n"
            ),
        );
    }
    put(
        "provider/src/lib.rs",
        "compile_error!(\"provider must not be linked\");",
    );
    put(
        "protocol/src/lib.rs",
        "mod thread_id; pub use thread_id::ThreadId;",
    );
    put(
        "state/src/lib.rs",
        "mod runtime; mod model; pub use runtime::StateRuntime; pub use model::DirectionalThreadSpawnEdgeStatus;",
    );
    put(
        "state/src/runtime.rs",
        "mod threads; use codex_protocol::ThreadId;",
    );
    put(
        "state/src/model/mod.rs",
        "mod graph; pub use graph::DirectionalThreadSpawnEdgeStatus;",
    );
    let contracts = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/agent_graph");
    for name in ["lib", "error", "local", "store", "types"] {
        let text = fs::read_to_string(contracts.join(format!("{name}.rs.in"))).unwrap();
        put(&format!("graph/src/{name}.rs"), &text);
    }
    let cases = [
        (
            "protocol/src/thread_id.rs",
            "thread_id.rs.in",
            "Uuid::parse_str",
            "Uuid::nil",
        ),
        (
            "state/src/model/graph.rs",
            "graph.rs.in",
            "snake_case",
            "kebab-case",
        ),
        (
            "state/migrations/0021_thread_spawn_edges.sql",
            "edges.sql",
            "PRIMARY KEY",
            "UNIQUE",
        ),
        (
            "state/src/runtime/threads.rs",
            "queries.rs.in",
            "depth ASC",
            "depth DESC",
        ),
        ("graph/src/local.rs", "local.rs.in", "::Open", "::Closed"),
    ];
    for (path, snapshot, _, _) in cases {
        put(path, &fs::read_to_string(contracts.join(snapshot)).unwrap());
    }
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rust2blood"))
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap()
    };
    let library = || run(&["libraries", ".", "codex-agent-graph-store"]);
    let graph = library();
    assert!(
        graph.status.success(),
        "{}",
        String::from_utf8_lossy(&graph.stderr)
    );
    let units: Vec<serde_json::Value> = serde_json::from_slice(&graph.stdout).unwrap();
    assert_eq!(units.len(), 1);
    assert_eq!(units[0]["dependencies"], serde_json::json!([]));
    let source = units[0]["source"].as_str().unwrap();
    assert!(source.starts_with("namespace codex_agent_graph_store\n\n"));
    assert!(source.contains("pub service AgentGraphStore"));
    let all = run(&["workspace", "."]);
    assert!(
        all.status.success(),
        "{}",
        String::from_utf8_lossy(&all.stderr)
    );
    assert!(
        String::from_utf8_lossy(&all.stdout).contains(&source.replacen(
            "namespace codex_agent_graph_store",
            "namespace codex_packages.p_codex_agent_graph_store",
            1
        ))
    );
    for (path, snapshot, before, after) in cases {
        let text = fs::read_to_string(contracts.join(snapshot)).unwrap();
        put(path, &text.replace(before, after));
        let rejected = library();
        assert!(
            !rejected.status.success() && rejected.stdout.is_empty(),
            "{path}"
        );
        put(path, &text);
    }
    let manifest = fs::read_to_string(root.join("graph/Cargo.toml")).unwrap();
    put("graph/Cargo.toml", &manifest.replace("\"rc\", ", ""));
    assert!(!library().status.success());
    let all = run(&["workspace", "."]);
    assert!(all.status.success());
    assert!(
        String::from_utf8_lossy(&all.stderr).contains("unsupported\tcodex-agent-graph-store\t")
    );
    assert!(!String::from_utf8_lossy(&all.stdout).contains("pub service AgentGraphStore"));
    fs::remove_dir_all(root).unwrap();
}
