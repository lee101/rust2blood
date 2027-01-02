use super::{Platform, Port, Source};

pub(super) const PORT: Port = Port {
    package: "codex-worktree",
    platform: Platform::Linux,
    source: Source::Pinned("0.180.0-infinity.1", include_str!("sources.sha256")),
    deps: &[
        ("anyhow", true, &[]),
        ("codex-git-utils", true, &[]),
        ("codex-protocol", true, &[]),
        ("codex-utils-process", true, &[]),
        ("dunce", true, &[]),
        ("serde", true, &["rc", "derive"]),
        ("serde_json", true, &[]),
        ("tempfile", true, &[]),
        ("uuid", true, &["v4"]),
    ],
    types: &[
        "CreateWorktree",
        "ManagedWorktree",
        "WorktreeError",
        "WorktreeManager",
        "WorktreeSettings",
    ],
    functions: &[("default_worktree_base", 1)],
    code: concat!(
        "namespace @SELF@\n",
        "// blood unit: lib.blood\n",
        include_str!("lib.blood"),
        "// blood unit: settings.blood\n",
        include_str!("settings.blood"),
        "// blood unit: paths.blood\n",
        include_str!("paths.blood"),
        "// blood unit: git.blood\n",
        include_str!("git.blood"),
        "// blood unit: metadata.blood\n",
        include_str!("metadata.blood"),
    ),
};
