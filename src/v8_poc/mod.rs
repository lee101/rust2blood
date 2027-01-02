use super::{Platform, Port, Source};

pub(super) const PORT: Port = Port {
    package: "codex-v8-poc",
    platform: Platform::Linux,
    source: Source::Pinned("0.180.0-infinity.1", include_str!("sources.sha256")),
    deps: &[("v8", true, &[])],
    types: &[],
    functions: &[
        ("bazel_target", 0),
        ("embedded_v8_version", 0),
        ("linked_v8_has_sandbox", 0),
    ],
    code: concat!(
        "namespace @SELF@\n",
        "// blood unit: lib.blood\n",
        include_str!("lib.blood"),
    ),
};
