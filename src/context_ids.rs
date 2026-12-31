//! UUID-backed thread allocations and their narrow protocol wire binding.
use super::{inside, links, string};
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};
use syn::{File, Item, visit_mut::VisitMut};

pub const PACKAGE: &str = "codex-thread-context-ids";
const SOURCE: &str = include_str!("context_ids.rs.in");
const SUPPORT: &str = include_str!("context_support.rs.in");

pub fn inline_protocol(pkg: &Value, dep: &Value) -> bool {
    let binding = if pkg["name"] == super::instructions::PACKAGE {
        dep["name"] == "codex-extension-api"
    } else if pkg["name"] == super::plugins::PACKAGE {
        dep["name"] == "codex-exec-server-protocol"
    } else if pkg["name"] == super::memories_read::PACKAGE {
        dep["name"] == "codex-protocol" || dep["name"] == "codex-shell-command"
    } else {
        (pkg["name"] == PACKAGE
            || pkg["name"] == super::milestones::PACKAGE
            || pkg["name"] == super::output::PACKAGE
            || pkg["name"] == super::fragments::PACKAGE
            || pkg["name"] == super::content_support::PACKAGE
            || pkg["name"] == super::approval::PACKAGE
            || pkg["name"] == super::sandbox_summary::PACKAGE)
            && dep["name"] == "codex-protocol"
    };
    binding
        && plain(dep)
        && dep["source"].is_null()
        && dep["path"].is_string()
        && dep["features"].as_array().is_some_and(Vec::is_empty)
}

fn plain(dep: &Value) -> bool {
    dep["kind"].is_null()
        && dep["rename"].is_null()
        && dep["target"].is_null()
        && dep["optional"] == false
        && dep["uses_default_features"] == true
}

struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}

pub(super) fn parse(text: &str) -> Result<File, String> {
    let mut file = syn::parse_file(text).map_err(|e| e.to_string())?;
    StripDocs.visit_file_mut(&mut file);
    Ok(file)
}

fn read(path: &Path) -> Result<File, String> {
    parse(&fs::read_to_string(path).map_err(|e| e.to_string())?)
}

fn check(file: File, expected: &str) -> Result<(), String> {
    if file.into_token_stream().to_string() != parse(expected)?.into_token_stream().to_string() {
        return Err("unsupported context ID allocation or protocol representation".into());
    }
    Ok(())
}

// Skip unrelated declarations before rendering large enum or function bodies.
// A name match alone never authorizes a binding.
pub(super) fn contains_decl(file: &File, decl: &Item, tokens: &str) -> bool {
    fn name(item: &Item) -> Option<&syn::Ident> {
        match item {
            Item::Struct(s) => Some(&s.ident),
            Item::Enum(e) => Some(&e.ident),
            Item::Fn(f) => Some(&f.sig.ident),
            Item::Mod(m) => Some(&m.ident),
            Item::Const(c) => Some(&c.ident),
            _ => None,
        }
    }
    let key = name(decl);
    file.items.iter().any(|item| {
        std::mem::discriminant(item) == std::mem::discriminant(decl)
            && name(item) == key
            && item.to_token_stream().to_string() == tokens
    })
}

pub(super) fn require(file: &File, expected: &str) -> Result<(), String> {
    for decl in parse(expected)?.items {
        let tokens = decl.to_token_stream().to_string();
        if !contains_decl(file, &decl, &tokens) {
            return Err(format!("missing context ID binding: {tokens}"));
        }
    }
    Ok(())
}

pub(super) fn protocol(root: &Path, path: &Path, thread_only: bool) -> Result<(), String> {
    let dir = path.canonicalize().map_err(|e| e.to_string())?;
    if !dir.starts_with(root) {
        return Err("protocol outside workspace".into());
    }
    let source = |name: &str| {
        read(&inside(
            &dir,
            string_path(&dir.join("src").join(format!("{name}.rs")))?,
        )?)
    };
    let lib = source("lib")?;
    for (module, ty, method, expected) in [
        (
            "response_item_id",
            "ResponseItemId",
            "with_suffix",
            r#"impl ResponseItemId {
            pub fn with_suffix(prefix: &str, suffix: impl fmt::Display) -> Self {
                Self::Text(format!("{prefix}_{suffix}"))
            }
        }"#,
        ),
        (
            "response_item_id",
            "ResponseItemId",
            "for_admitted_user_input",
            r#"impl ResponseItemId {
            pub fn for_admitted_user_input(uuid: uuid::Uuid) -> Self {
                Self::with_suffix("msg_input", uuid)
            }
        }"#,
        ),
        (
            "context_window_id",
            "ContextWindowId",
            "new_uuid_v7",
            r#"impl ContextWindowId {
            pub fn new_uuid_v7() -> Self { Self::Text(Uuid::now_v7().to_string()) }
        }"#,
        ),
        (
            "thread_id",
            "ThreadId",
            "fmt",
            r#"impl Display for ThreadId {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Display::fmt(&self.uuid, f) }
        }"#,
        ),
    ] {
        if thread_only && ty != "ThreadId" {
            continue;
        }
        require(&lib, &format!("mod {module}; pub use {module}::{ty};"))?;
        let mut file = source(module)?;
        if ty != "ResponseItemId" {
            require(&file, "use uuid::Uuid;")?;
        }
        if ty == "ThreadId" {
            require(
                &file,
                r#"use std::fmt::Display;
                #[derive(Debug, Clone, Copy, PartialEq, Eq, TS, Hash)]
                #[ts(type = "string")]
                pub struct ThreadId { pub(crate) uuid: Uuid, }"#,
            )?;
        }
        file.items.retain_mut(|i| {
            let Item::Impl(block) = i else { return false };
            if !matches!(&*block.self_ty,syn::Type::Path(p) if p.path.is_ident(ty)) {
                return false;
            }
            if method == "fmt"
                && !block
                    .trait_
                    .as_ref()
                    .is_some_and(|(_, p, _)| p.is_ident("Display"))
            {
                return false;
            }
            block
                .items
                .retain(|item| matches!(item,syn::ImplItem::Fn(f) if f.sig.ident==method));
            !block.items.is_empty()
        });
        check(file, expected)?;
    }
    Ok(())
}

fn string_path(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| "non-UTF8 protocol path".into())
}

pub fn translate(root: &Path, source: &Path, ns: &str, deps: &[Value]) -> Result<String, String> {
    let protocol_dep = deps.iter().find(|d| {
        d["name"] == "codex-protocol"
            && d["source"].is_null()
            && d["features"].as_array().is_some_and(Vec::is_empty)
    });
    if deps.len() != 2
        || !deps.iter().all(plain)
        || !deps.iter().any(|d| {
            d["name"] == "uuid"
                && d["req"] == "^1"
                && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                && d["features"] == serde_json::json!(["v5", "v7"])
        })
    {
        return Err("unsupported context ID dependencies".into());
    }
    let path = string(protocol_dep.ok_or("missing protocol binding")?, "path")?;
    check(read(source)?, SOURCE)?;
    protocol(root, Path::new(path), false)?;
    Ok(format!(
        "namespace {ns}\n\n{}",
        include_str!("context_ids.blood")
    ))
}

pub fn support(
    source: &Path,
    ns: &str,
    deps: &[Value],
    libs: &BTreeMap<String, links::Library>,
) -> Result<String, String> {
    let [dep] = deps else {
        return Err("expected one allocator dependency".into());
    };
    let lib = libs
        .get(string(dep, "path")?)
        .filter(|l| {
            plain(dep)
                && dep["name"] == PACKAGE
                && dep["features"] == serde_json::json!([])
                && l.backend == links::Backend::ContextIds
                && l.name == "codex_thread_context_ids"
        })
        .ok_or("missing checked thread context allocator")?;
    check(read(source)?, SUPPORT)?;
    let allocator = format!("{}.ThreadContextIds", lib.namespace);
    Ok(format!(
        "namespace {ns}\n\npub fn thread_context_ids() -> {allocator} {{ {allocator}.for_thread() }}\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn declaration_filters_still_check_bodies_and_unnamed_imports() {
        let file = parse("use a::Id; fn other() {} fn id() -> u8 { 1 }").unwrap();
        require(&file, "fn id() -> u8 { 1 } use a::Id;").unwrap();
        assert!(require(&file, "fn id() -> u8 { 2 }").is_err());
        assert!(require(&file, "use b::Id;").is_err());
    }

    #[test]
    fn refuses_changed_namespaces_or_allocation_sites() {
        for (from, to) in [
            ("NAMESPACE_OID", "NAMESPACE_DNS"),
            ("now_v7", "new_v4"),
            ("for_admitted_user_input", "for_other_input"),
            ("thread.to_string().as_bytes()", "thread.as_bytes()"),
            ("uuid::Uuid", "other::Uuid"),
        ] {
            assert!(check(parse(&SOURCE.replace(from, to)).unwrap(), SOURCE).is_err());
        }
        assert!(
            check(
                parse(&SUPPORT.replace("for_thread", "default")).unwrap(),
                SUPPORT
            )
            .is_err()
        );
    }
}
