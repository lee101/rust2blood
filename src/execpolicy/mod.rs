//! In-memory execution rules, separate from Starlark parsing and enforcement.
use super::{context_ids::parse, inside, links};
use crate::target::Target;
use caseless::Caseless;
use quote::ToTokens;
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write, fs, path::Path, sync::OnceLock};
use unicode_normalization::{UnicodeNormalization, char::canonical_combining_class};

pub const PACKAGE: &str = "codex-execpolicy-rules";
const SOURCES: [(&str, &str); 6] = [
    ("lib.rs", include_str!("lib.rs.in")),
    ("policy.rs", include_str!("policy.rs.in")),
    ("rule.rs", include_str!("rule.rs.in")),
    ("decision.rs", include_str!("decision.rs.in")),
    ("error.rs", include_str!("error.rs.in")),
    ("executable_name.rs", include_str!("executable_name.rs.in")),
];

fn check(text: &str, expected: &str) -> Result<(), String> {
    if parse(text)?.into_token_stream().to_string()
        != parse(expected)?.into_token_stream().to_string()
    {
        return Err("unsupported policy semantics".into());
    }
    Ok(())
}

// Lower the checked Result-returning match arms, expanding literal alternatives.
fn parse_arms(source: &str, owner: &str) -> Result<String, String> {
    let file = parse(source)?;
    let method = crate::headers::method(&file, owner, "parse")?;
    let [syn::Stmt::Expr(syn::Expr::Match(m), None)] = method.block.stmts.as_slice() else {
        return Err("expected policy string match".into());
    };
    let mut output = String::new();
    for arm in &m.arms {
        if matches!(arm.pat, syn::Pat::Ident(_)) {
            continue;
        }
        let syn::Expr::Call(call) = arm.body.as_ref() else {
            return Err("expected Ok".into());
        };
        let Some(syn::Expr::Path(variant)) = call.args.first() else {
            return Err("expected variant".into());
        };
        let value = &variant.path.segments.last().ok_or("empty variant")?.ident;
        let patterns = match &arm.pat {
            syn::Pat::Or(options) => options.cases.iter().collect::<Vec<_>>(),
            single => vec![single],
        };
        for pattern in patterns {
            let syn::Pat::Lit(syn::ExprLit {
                lit: syn::Lit::Str(key),
                ..
            }) = pattern
            else {
                return Err("expected literal".into());
            };
            writeln!(
                output,
                "        {:?} => .{value},",
                key.value().replace('$', "$$")
            )
            .unwrap();
        }
    }
    Ok(output.trim_end().to_owned())
}

// Fixed-width indexes permit binary search directly on the literal pool.
// Emit NFD of each fold result too; combining marks are ordered at runtime.
fn mapping(index: &mut String, data: &mut String, c: char, seq: impl Iterator<Item = char>) {
    let before = data.len();
    for item in seq {
        write!(data, "{:06x}", item as u32).unwrap();
    }
    let n = (data.len() - before) / 6;
    assert!(n < 16 && before / 6 < 65536);
    write!(index, "{:06x}{:04x}{n:x}", c as u32, before / 6).unwrap();
}
fn tables() -> &'static str {
    static TABLES: OnceLock<String> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut nfd = String::new();
        let mut fold = String::new();
        let mut data = String::new();
        let mut classes = String::new();
        let mut escapes = String::new();
        let mut escaped = false;
        for c in '\0'..=char::MAX {
            let cp = c as u32;
            let next = c != '\'' && c.escape_debug().count() > 1;
            if escaped != next {
                write!(escapes, "{cp:06x}").unwrap();
                escaped = next;
            }
            let class = canonical_combining_class(c);
            if class != 0 {
                write!(classes, "{cp:06x}{class:02x}").unwrap();
            }
            if (0xac00..=0xd7a3).contains(&cp) {
                continue;
            }
            let one = std::iter::once(c);
            if !one.clone().nfd().eq(one.clone()) {
                mapping(&mut nfd, &mut data, c, one.nfd());
            } else if !one.clone().default_case_fold().eq(one.clone()) {
                mapping(&mut fold, &mut data, c, one.default_case_fold().nfd());
            }
        }
        let mut out = String::new();
        for (name, table) in [
            ("NFD", nfd),
            ("FOLD", fold),
            ("CLASS", classes),
            ("SCALARS", data),
            ("ESCAPES", escapes),
        ] {
            writeln!(out, "priv const {name}: str = \"{table}\"").unwrap();
        }
        out
    })
}

pub fn translate(
    source: &Path,
    ns: &str,
    target: &Target,
    deps: &[Value],
    libs: &BTreeMap<String, links::Library>,
) -> Result<String, String> {
    if !target.dependency("cfg(unix)", "")?
        || source.file_name().and_then(|n| n.to_str()) != Some("lib.rs")
    {
        return Err("expected Unix execpolicy-rules library".into());
    }
    let expected = [
        ("caseless", "^0.2.2"),
        ("unicode-normalization", "^0.1.25"),
        ("multimap", "^0.10.0"),
        ("serde", "^1"),
        ("thiserror", "^2.0.17"),
        ("shlex", "^1.3.0"),
        ("codex-utils-absolute-path", "*"),
    ];
    if deps.len() != expected.len()
        || !expected.iter().all(|&(name, req)| {
            deps.iter().any(|d| {
                let features = if name == "serde" {
                    serde_json::json!(["rc", "derive"])
                } else {
                    serde_json::json!([])
                };
                d["name"] == name
                    && d["req"] == req
                    && d["features"] == features
                    && d["uses_default_features"] == true
                    && d["kind"].is_null()
                    && d["target"].is_null()
                    && d["rename"].is_null()
                    && d["optional"] == false
                    && if req == "*" {
                        d["source"].is_null()
                    } else {
                        d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                    }
            })
        })
    {
        return Err("unsupported policy dependencies".into());
    }
    let abs = deps
        .iter()
        .find(|d| d["name"] == "codex-utils-absolute-path")
        .and_then(|d| d["path"].as_str())
        .and_then(|p| libs.get(p))
        .filter(|l| {
            l.backend == links::Backend::AbsolutePaths && l.name == "codex_utils_absolute_path"
        })
        .ok_or("missing absolute path library")?;
    let dir = source.parent().ok_or("missing source folder")?;
    let mut rules = include_str!("rules.blood").to_owned();
    for (name, model) in SOURCES {
        let path = inside(dir, dir.join(name).to_str().ok_or("invalid module path")?)?;
        let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
        check(&src, model).map_err(|e| format!("{name}: {e}"))?;
        match name {
            "rule.rs" => {
                rules = rules.replace("@PROTOCOLS@", &parse_arms(&src, "NetworkRuleProtocol")?)
            }
            "decision.rs" => rules = rules.replace("@DECISIONS@", &parse_arms(&src, "Decision")?),
            _ => {}
        }
    }
    let body = [
        include_str!("unicode.blood"),
        &rules,
        include_str!("policy.blood"),
        include_str!("requirements.blood"),
        include_str!("examples.blood"),
    ]
    .join("\n")
    .replace("@PATH@", &abs.namespace);
    Ok(format!("namespace {ns}\n\n{}\n{body}", tables()))
}

#[test]
fn rejects_policy_drift() {
    let arms = parse_arms(include_str!("rule.rs.in"), "NetworkRuleProtocol").unwrap();
    assert_eq!(arms.matches("=> .Https,").count(), 3);
    assert!(
        !parse_arms(include_str!("decision.rs.in"), "Decision")
            .unwrap()
            .contains("PromptUser")
    );
    for (name, model) in SOURCES {
        check(model, model).unwrap();
        let needle = match name {
            "rule.rs" => "default_case_fold",
            "policy.rs" => "can_weaken_fallback",
            "error.rs" => "ExampleDidMatch",
            "decision.rs" => "PromptUser",
            "executable_name.rs" => "file_name",
            _ => "pub use",
        };
        assert!(check(&model.replace(needle, "different"), model).is_err());
    }
}
