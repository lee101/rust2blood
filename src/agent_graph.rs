//! Bind the spawn-edge store, not the rest of the state or protocol crates.
use super::{array, context_ids, inside, string};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{fs, path::Path};

pub const PACKAGE: &str = "codex-agent-graph-store";
const SOURCES: &[(&str, &str)] = &[
    ("lib.rs", include_str!("agent_graph/lib.rs.in")),
    ("error.rs", include_str!("agent_graph/error.rs.in")),
    ("local.rs", include_str!("agent_graph/local.rs.in")),
    ("store.rs", include_str!("agent_graph/store.rs.in")),
    ("types.rs", include_str!("agent_graph/types.rs.in")),
];
const QUERIES: &str = include_str!("agent_graph/queries.rs.in");
const SCHEMA: &str = include_str!("agent_graph/edges.sql");

fn plain(d: &Value, defaults: bool, features: &[&str]) -> bool {
    d["kind"].is_null()
        && d["target"].is_null()
        && d["rename"].is_null()
        && d["optional"] == false
        && d["uses_default_features"] == defaults
        && d["features"] == serde_json::json!(features)
}

fn path_dep(d: &Value) -> bool {
    plain(d, true, &[]) && d["req"] == "*" && d["source"].is_null() && d["path"].is_string()
}

pub fn bound(pkg: &Value, d: &Value) -> bool {
    pkg["name"] == PACKAGE
        && (d["name"] == "codex-protocol" || d["name"] == "codex-state")
        && path_dep(d)
}

fn dependency<'a>(pkg: &'a Value, name: &str) -> Result<&'a Value, String> {
    let mut matches = array(pkg, "dependencies")?
        .iter()
        .filter(|d| d["name"] == name);
    match (matches.next(), matches.next()) {
        (Some(dep), None) => Ok(dep),
        _ => Err(format!("expected one agent graph dependency {name}")),
    }
}

fn registry(
    pkg: &Value,
    name: &str,
    req: &str,
    defaults: bool,
    features: &[&str],
) -> Result<(), String> {
    let d = dependency(pkg, name)?;
    if !plain(d, defaults, features)
        || d["req"] != req
        || d["source"] != "registry+https://github.com/rust-lang/crates.io-index"
        || !d["path"].is_null()
    {
        return Err(format!("unsupported agent graph dependency {name}"));
    }
    Ok(())
}

fn member<'a>(
    root: &Path,
    pkg: &Value,
    name: &str,
    members: &'a [&Value],
) -> Result<(&'a Value, std::path::PathBuf), String> {
    let dep = dependency(pkg, name)?;
    if !bound(pkg, dep) {
        return Err(format!("unsupported agent graph path dependency {name}"));
    }
    let dir = Path::new(string(dep, "path")?)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let member = members
        .iter()
        .copied()
        .find(|p| p["name"] == name)
        .ok_or_else(|| format!("missing workspace member {name}"))?;
    if inside(root, string(member, "manifest_path")?)? != dir.join("Cargo.toml") {
        return Err(format!("wrong agent graph dependency path for {name}"));
    }
    let [lib] = array(member, "targets")? else {
        return Err(format!("unsupported agent graph targets for {name}"));
    };
    if lib["kind"] != serde_json::json!(["lib"])
        || inside(&dir, string(lib, "src_path")?)? != dir.join("src/lib.rs")
    {
        return Err(format!("unsupported agent graph library for {name}"));
    }
    Ok((member, dir))
}

fn read(dir: &Path, name: &str) -> Result<String, String> {
    let path = inside(
        dir,
        dir.join(name).to_str().ok_or("non-UTF8 agent graph path")?,
    )?;
    fs::read_to_string(path).map_err(|e| e.to_string())
}

fn check(target: &Target, name: &str, text: &str, expected: &str) -> Result<(), String> {
    let mut file = context_ids::parse(text)?;
    target.resolve(&mut file)?;
    if file.into_token_stream().to_string()
        != context_ids::parse(expected)?
            .into_token_stream()
            .to_string()
    {
        return Err(format!("unsupported agent graph source in {name}"));
    }
    Ok(())
}

// Preserve the complete methods, including parameter ordering, both filtered
// traversal branches and the final UUID conversion. Ignore unrelated state APIs.
fn queries(source: &str) -> Result<(), String> {
    let mut file = context_ids::parse(source)?;
    file.items.retain_mut(|item| {
        let syn::Item::Impl(block) = item else {
            return false;
        };
        if !matches!(&*block.self_ty, syn::Type::Path(p) if p.path.is_ident("StateRuntime")) {
            return false;
        }
        block.items.retain(|item| {
            matches!(item, syn::ImplItem::Fn(f) if matches!(
                f.sig.ident.to_string().as_str(),
                "upsert_thread_spawn_edge" | "set_thread_spawn_edge_status"
                | "list_thread_spawn_children" | "list_thread_spawn_children_with_status"
                | "list_thread_spawn_descendants" | "list_thread_spawn_descendants_with_status"
                | "list_thread_spawn_children_matching" | "list_thread_spawn_descendants_matching"
            ))
        });
        !block.items.is_empty()
    });
    if file.into_token_stream().to_string()
        != context_ids::parse(QUERIES)?.into_token_stream().to_string()
    {
        return Err("unsupported agent graph state queries".into());
    }
    Ok(())
}

fn projections(
    root: &Path,
    pkg: &Value,
    members: &[&Value],
    target: &Target,
) -> Result<(), String> {
    if array(pkg, "dependencies")?.len() != 4 {
        return Err("unexpected agent graph dependencies".into());
    }
    registry(pkg, "serde", "^1", true, &["rc", "derive"])?;
    registry(pkg, "thiserror", "^2.0.17", true, &[])?;
    let (protocol, ids) = member(root, pkg, "codex-protocol", members)?;
    let (state, db) = member(root, pkg, "codex-state", members)?;
    let state_ids = dependency(state, "codex-protocol")?;
    if !path_dep(state_ids) || state_ids["path"] != dependency(pkg, "codex-protocol")?["path"] {
        return Err("agent graph state uses a different protocol".into());
    }
    registry(protocol, "uuid", "^1", true, &["serde", "v7", "v4"])?;
    registry(state, "strum", "^0.27.2", true, &["derive"])?;
    registry(
        state,
        "sqlx",
        "=0.9.1",
        false,
        &[
            "chrono",
            "json",
            "migrate",
            "runtime-tokio",
            "tls-rustls",
            "sqlite-bundled",
            "time",
            "uuid",
        ],
    )?;
    context_ids::protocol(root, &ids, true)?;
    check(
        target,
        "thread_id.rs",
        &read(&ids, "src/thread_id.rs")?,
        include_str!("agent_graph/thread_id.rs.in"),
    )?;
    for (path, expected) in [
        (
            "src/lib.rs",
            "mod model; mod runtime; pub use model::DirectionalThreadSpawnEdgeStatus; pub use runtime::StateRuntime;",
        ),
        (
            "src/model/mod.rs",
            "mod graph; pub use graph::DirectionalThreadSpawnEdgeStatus;",
        ),
        (
            "src/runtime.rs",
            "mod threads; use codex_protocol::ThreadId;",
        ),
    ] {
        context_ids::require(&context_ids::parse(&read(&db, path)?)?, expected)?;
    }
    check(
        target,
        "graph.rs",
        &read(&db, "src/model/graph.rs")?,
        include_str!("agent_graph/graph.rs.in"),
    )?;
    if read(&db, "migrations/0021_thread_spawn_edges.sql")?.trim() != SCHEMA.trim() {
        return Err("unsupported agent graph SQLite schema".into());
    }
    queries(&read(&db, "src/runtime/threads.rs")?)
}

pub fn translate(
    root: &Path,
    source: &Path,
    ns: &str,
    target: &Target,
    pkg: &Value,
    members: &[&Value],
) -> Result<String, String> {
    if !target.dependency("cfg(unix)", "")? {
        return Err("agent graph SQLite driver requires a Unix target".into());
    }
    if !source.ends_with("src/lib.rs") {
        return Err("unexpected agent graph library path".into());
    }
    let dir = source
        .parent()
        .ok_or("missing agent graph source directory")?;
    for &(name, expected) in SOURCES {
        check(target, name, &read(dir, name)?, expected)?;
    }
    projections(root, pkg, members, target)?;
    let body = include_str!("agent_graph.blood");
    if body.trim().is_empty() {
        return Err("missing agent graph backend".into());
    }
    Ok(format!("namespace {ns}\n\n{body}"))
}
