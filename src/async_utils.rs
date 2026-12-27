//! Lower the watch, cancellation and retry primitives as a single unit.
use quote::ToTokens;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use syn::{BinOp, Expr, File, Item, Lit, visit_mut::VisitMut};

const LIB: &str = include_str!("async_lib.rs.in");
const BACKOFF: &str = include_str!("async_backoff.rs.in");
pub fn accepts(deps: &[Value]) -> bool {
    let active: Vec<_> = deps.iter().filter(|d| d["kind"] != "dev").collect();
    active.len() == 3
        && active.iter().all(|d| {
            let (Some(version), Some(features)) = (d["req"].as_str(), d["features"].as_array())
            else {
                return false;
            };
            let compatible = match d["name"].as_str() {
                Some("rand") => version == "^0.9" && features.is_empty(),
                Some("tokio-util") => version == "^0.7.18" && features.is_empty(),
                Some("tokio") => {
                    (version == "^1" || version.starts_with("^1."))
                        && features
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<BTreeSet<_>>()
                            == BTreeSet::from(["macros", "rt", "rt-multi-thread", "sync", "time"])
                }
                _ => false,
            };
            compatible
                && d["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                && d["rename"].is_null()
                && d["kind"].is_null()
                && d["target"].is_null()
                && d["uses_default_features"] == true
                && d["optional"] == false
        })
}

struct StripDocs;
impl VisitMut for StripDocs {
    fn visit_attributes_mut(&mut self, attrs: &mut Vec<syn::Attribute>) {
        attrs.retain(|a| !a.path().is_ident("doc"));
    }
}

// Accept exact integer literals and checked multiplication for the thread
// stack and delay constants. Refuse other expressions instead of evaluating
// arbitrary Rust, and keep every other part of the state machine pinned.
fn integer(expr: &Expr) -> Option<u64> {
    match expr {
        Expr::Lit(l) if l.attrs.is_empty() => {
            let Lit::Int(value) = &l.lit else { return None };
            if !value.suffix().is_empty() {
                return None;
            }
            value.base10_parse().ok()
        }
        Expr::Binary(b) if b.attrs.is_empty() && matches!(b.op, BinOp::Mul(_)) => {
            integer(&b.left)?.checked_mul(integer(&b.right)?)
        }
        _ => None,
    }
}

fn normalize(mut file: File, key: &str) -> Result<(String, u64), String> {
    StripDocs.visit_file_mut(&mut file);
    let mut value = None;
    for item in &mut file.items {
        if let Item::Const(c) = item
            && c.ident == key
        {
            value = integer(&c.expr);
            *c.expr = syn::parse_quote!(0);
        }
    }
    Ok((
        file.into_token_stream().to_string(),
        value.ok_or_else(|| format!("unsupported constant {key}"))?,
    ))
}

fn validate(file: File, reference: &str, key: &str) -> Result<u64, String> {
    let (syntax, value) = normalize(file, key)?;
    let expected = syn::parse_file(reference).map_err(|e| e.to_string())?;
    if syntax != normalize(expected, key)?.0 {
        return Err("unsupported async cancellation, completion or backoff semantics".into());
    }
    Ok(value)
}

pub fn translate(
    file: File,
    backoff: &str,
    ns: &str,
    types: &mut BTreeMap<String, String>,
    exports: &mut BTreeMap<String, usize>,
) -> Result<String, String> {
    let stack = validate(file, LIB, "THREAD_STACK_SIZE_BYTES")?;
    let delay = validate(
        syn::parse_file(backoff).map_err(|e| e.to_string())?,
        BACKOFF,
        "INITIAL_DELAY_MS",
    )?;
    if !(1..=1 << 53).contains(&delay) {
        return Err("delay must be positive and exactly representable".into());
    }
    let positive_limit = 64 - delay.ilog2();
    let negative_limit = delay.ilog2() + 1;
    let code = include_str!("async_utils.blood")
        .replace("@STACK@", &stack.to_string())
        .replace("@DELAY@", &delay.to_string())
        .replace("@POSITIVE_LIMIT@", &positive_limit.to_string())
        .replace("@NEGATIVE_LIMIT@", &negative_limit.to_string());
    types.insert("CancelErr".into(), format!("{ns}.CancelErr"));
    exports.insert("pending_completion".into(), 1);
    Ok(format!("namespace {ns}\n\n{code}"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_changed_select_or_backoff() {
        for (input, pattern) in [
            (LIB.replace("token.cancelled()", "token.cancel()"), LIB),
            (
                LIB.replace("has_changed().is_ok()", "has_changed().is_err()"),
                LIB,
            ),
            (BACKOFF.replace("0.9..1.1", "0.0..2.0"), BACKOFF),
        ] {
            let key = if pattern == LIB {
                "THREAD_STACK_SIZE_BYTES"
            } else {
                "INITIAL_DELAY_MS"
            };
            assert!(validate(syn::parse_file(&input).unwrap(), pattern, key).is_err());
        }
    }
    #[test]
    fn derives_limits_from_rust_constants() {
        let emit = |delay: &str| {
            translate(
                syn::parse_file(&LIB.replace("16 * 1024", "4 * 1024")).unwrap(),
                &BACKOFF.replace("= 200;", &format!("= {delay};")),
                "example",
                &mut BTreeMap::new(),
                &mut BTreeMap::new(),
            )
        };
        let code = emit("512").unwrap();
        assert!(code.contains("u64 = 4194304"));
        assert!(code.contains("negative >= 10"));
        assert!(code.contains("exponent >= 55"));
        assert!(code.contains("base: u64 = 512"));
        assert!(emit("0").is_err());
        assert!(emit("9007199254740993").is_err());
        assert!(emit("derive_delay()").is_err());
        assert!(emit("18446744073709551615 * 2").is_err());
    }
}
