//! Translate the Unix helper and the process-group operation it imports.
//! Other PTY operations are not supplied by this binding.
use super::{context_ids::parse, inside, links, string};
use crate::target::Target;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};
use syn::{Expr, Item, Lit};

pub const PACKAGE: &str = "codex-http-headers-helper";
const SOURCE: &str = include_str!("headers_helper.rs.in");
const GROUP: &str = include_str!("headers_helper_group.rs.in");

pub fn group_dep(pkg: &Value, d: &Value) -> bool {
    pkg["name"] == PACKAGE
        && d["name"] == "codex-utils-pty"
        && d["kind"].is_null()
        && d["path"].is_string()
        && d["source"].is_null()
}

fn group_body(text: &str, target: &Target) -> Result<String, String> {
    let mut file = parse(text)?;
    file.items.retain(|item| {
        matches!(item, Item::Fn(f) if f.sig.ident == "kill_process_group"
            || f.sig.ident == "signal_process_group_id")
    });
    target.resolve(&mut file)?;
    Ok(file.into_token_stream().to_string())
}

fn int(e: &Expr) -> Result<u64, String> {
    if let Expr::Lit(v) = e
        && let Lit::Int(n) = &v.lit
    {
        return n.base10_parse().map_err(|e| e.to_string());
    }
    Err("expected literal bound".into())
}

fn emit(text: &str, ns: &str, process: &str) -> Result<String, String> {
    let file = parse(text)?;
    if file.to_token_stream().to_string() != parse(SOURCE)?.to_token_stream().to_string() {
        return Err("unsupported headers helper containment, bounds or validation".into());
    }
    let mut timeout = None;
    let mut limit = None;
    for item in &file.items {
        if let Item::Const(c) = item {
            if c.ident == "HELPER_TIMEOUT"
                && let Expr::Call(call) = &*c.expr
            {
                timeout = int(&call.args[0])?.checked_mul(1_000_000_000);
            }
            if c.ident == "MAX_HELPER_OUTPUT_BYTES"
                && let Expr::Binary(b) = &*c.expr
            {
                limit = int(&b.left)?.checked_mul(int(&b.right)?);
            }
        }
    }
    let validators = include_str!("headers.blood")
        .split_once("priv fn nonblank")
        .ok_or("missing HTTP validators")?
        .0;
    let body = include_str!("headers_helper.blood")
        .replace("@PROCESS@", process)
        .replace(
            "@NS@",
            &timeout.ok_or("missing helper deadline")?.to_string(),
        )
        .replace("@LIMIT@", &limit.ok_or("missing output cap")?.to_string());
    Ok(format!(
        "namespace {ns}\n\n{validators}{}",
        body.trim_start()
    ))
}

pub fn translate(
    root: &Path,
    path: &Path,
    ns: &str,
    target: &Target,
    deps: &[Value],
    libs: &BTreeMap<String, links::Library>,
) -> Result<String, String> {
    if !target.dependency(r#"cfg(any(target_os="macos",target_os="linux"))"#, "")? {
        return Err("headers helper needs Unix process groups".into());
    }
    let expected = [
        ("anyhow", "^1", vec![]),
        ("http", "^1.3.1", vec![]),
        ("serde", "^1", vec!["rc"]),
        ("serde_json", "^1.0.157", vec![]),
        ("tokio", "^1", vec!["io-util", "process", "time"]),
        ("codex-utils-pty", "*", vec![]),
        ("codex-utils-process", "*", vec![]),
    ];
    if deps.len() != expected.len()
        || !expected.iter().all(|(name, req, features)| {
            deps.iter().any(|d| {
                d["name"] == *name
                    && d["req"] == *req
                    && d["features"] == serde_json::json!(features)
                    && d["kind"].is_null()
                    && d["target"].is_null()
                    && d["rename"].is_null()
                    && d["optional"] == false
                    && d["uses_default_features"] == true
                    && if *req == "*" {
                        d["source"].is_null() && d["path"].is_string()
                    } else {
                        d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                    }
            })
        })
    {
        return Err("unsupported headers helper dependencies".into());
    }
    let dep = |name: &str| {
        string(
            deps.iter()
                .find(|d| d["name"] == name)
                .ok_or("missing process dependency")?,
            "path",
        )
    };
    let process = libs
        .get(dep("codex-utils-process")?)
        .filter(|lib| {
            lib.name == "codex_utils_process" && lib.exports.get("background_command") == Some(&1)
        })
        .ok_or("missing background command")?;
    let pty = Path::new(dep("codex-utils-pty")?);
    let read = |name: &str| {
        let path = pty.join(name);
        fs::read_to_string(inside(root, path.to_str().ok_or("invalid PTY path")?)?)
            .map_err(|e| e.to_string())
    };
    let module = parse(&read("src/lib.rs")?)?;
    let public = module.items.iter().any(|i| {
        matches!(i, Item::Mod(m) if m.ident == "process_group" && m.content.is_none()
            && m.attrs.is_empty() && matches!(m.vis, syn::Visibility::Public(_)))
    });
    if !public || group_body(&read("src/process_group.rs")?, target)? != group_body(GROUP, target)?
    {
        return Err("unsupported process group cleanup".into());
    }
    emit(
        &fs::read_to_string(path).map_err(|e| e.to_string())?,
        ns,
        &process.namespace,
    )
}

#[test]
fn checks_timeout_output_and_group_lifetime() {
    let code = emit(SOURCE, "demo", "proc").unwrap();
    assert!(
        code.contains("65536")
            && code.contains("10000000000")
            && code.contains("proc.background_command")
    );
    for (a, b) in [
        ("process_group(0)", "process_group(1)"),
        ("kill_on_drop(true)", "kill_on_drop(false)"),
        ("64 * 1024", "65 * 1024"),
        ("set_sensitive(true)", "set_sensitive(false)"),
        ("json.end()?", "()"),
    ] {
        assert!(emit(&SOURCE.replace(a, b), "demo", "proc").is_err());
    }
    for os in ["linux", "macos"] {
        let target = Target::parse(&format!(
            "unix\ntarget_os=\"{os}\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\""
        ))
        .unwrap();
        assert_ne!(
            group_body(GROUP, &target).unwrap(),
            group_body(&GROUP.replace("SIGKILL", "SIGTERM"), &target).unwrap()
        );
    }
}
