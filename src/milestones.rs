//! Lower the turn's single-owner registration and independently claimable predicates.
use super::{context_ids, string};
use quote::ToTokens;
use serde_json::Value;
use std::{fs, path::Path};

pub const PACKAGE: &str = "codex-turn-milestones";
const MODEL: &str = include_str!("milestones.rs.in");

fn emit(source: &str, ns: &str) -> Result<String, String> {
    let shape = |s: &str| context_ids::parse(s).map(|f| f.into_token_stream().to_string());
    if shape(source)? != shape(MODEL)? {
        return Err("unsupported turn milestone predicate, timing or ownership policy".into());
    }
    let mut output = format!("namespace {ns}\n\n{}", include_str!("milestones.blood"));
    for (watch, getter, flag, arg, predicate) in [
        (
            "AssistantText",
            "assistant_text",
            "text",
            "AssistantTextCandidate",
            "text",
        ),
        (
            "DirectAppsToolStart",
            "direct_apps_tool_start",
            "tool",
            "str",
            "uri",
        ),
    ] {
        output.push('\n');
        output.push_str(
            &include_str!("milestone_watch.blood")
                .replace("@WATCH@", watch)
                .replace("@GET@", getter)
                .replace("@FLAG@", flag)
                .replace("@ARG@", arg)
                .replace("@PRED@", predicate),
        );
    }
    Ok(output)
}

pub fn translate(
    root: &Path,
    pkg: &Value,
    source: &Path,
    ns: &str,
    deps: &[Value],
) -> Result<String, String> {
    let [dep] = deps else {
        return Err("expected only the thread ID dependency".into());
    };
    if !context_ids::inline_protocol(pkg, dep) {
        return Err("unsupported turn milestone dependency".into());
    }
    context_ids::protocol(root, Path::new(string(dep, "path")?), true)?;
    emit(&fs::read_to_string(source).map_err(|e| e.to_string())?, ns)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_rearming_or_repeated_registration() {
        let result = emit(MODEL, "probe").unwrap();
        assert_eq!(result.matches(".swap(false,.Relaxed)").count(), 2);
        assert!(!result.replace("@derive", "").contains('@'));
        for (a, b) in [
            ("swap(false", "swap(true"),
            (".take()", ".clone()"),
            ("watch.is_pending()", "true"),
            ("(self.observer)(observation);", ""),
        ] {
            assert!(emit(&MODEL.replace(a, b), "probe").is_err(), "{a}");
        }
    }
}
