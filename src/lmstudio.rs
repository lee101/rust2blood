//! LM Studio owns request construction and readiness; the host supplies routed HTTP.
use super::oss_http::{self, Dependency};
use crate::target::Target;
use serde_json::Value;
use std::path::Path;

pub const PACKAGE: &str = "codex-lmstudio";
const LIB: &str = include_str!("lmstudio_lib.rs.in");
const CLIENT: &str = include_str!("lmstudio_client.rs.in");
pub(super) const EXTERNAL: &[Dependency] = &[
    (
        "rustls",
        "^0.23.46",
        false,
        &["aws_lc_rs", "std", "prefer-post-quantum"],
    ),
    ("serde_json", "^1.0.157", true, &["arbitrary_precision"]),
    ("tokio", "^1", true, &["rt"]),
    ("tracing", "^0.1.44", true, &["log"]),
    ("which", "^8.0", true, &[]),
];
pub fn translate(
    root: &Path,
    ns: &str,
    target: &Target,
    pkg: &Value,
    members: &[&Value],
) -> Result<String, String> {
    oss_http::verify(
        root,
        target,
        pkg,
        members,
        EXTERNAL,
        &[("lib.rs", LIB), ("client.rs", CLIENT)],
    )?;
    Ok(format!(
        "namespace {ns}\n\n{}",
        include_str!("lmstudio.blood")
    ))
}

#[cfg(test)]
mod tests {
    use super::super::provider_services::check;
    use super::*;

    #[test]
    fn requires_unchanged_provider_logic() {
        let cfg = "unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\ntarget_pointer_width=\"64\"\ntarget_env=\"gnu\"";
        let target = Target::parse(cfg).unwrap();
        for (src, token) in [
            (LIB, "tokio::spawn"),
            (LIB, "openai/gpt-oss-20b"),
            (CLIENT, "from_secs(5)"),
            (CLIENT, "/models"),
            (CLIENT, "max_output_tokens"),
            (CLIENT, "--yes"),
            (CLIENT, "which::which"),
        ] {
            check(&target, src, src).unwrap();
            assert!(
                check(&target, &src.replace(token, "changed"), src).is_err(),
                "{token}"
            );
        }
    }
}
