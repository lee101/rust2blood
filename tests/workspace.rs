use std::{fs, process::Command};
#[test]
fn cargo_uses_manifest_targets_and_never_partially_emits_a_package() {
    let root = std::env::temp_dir().join(format!("r2b-workspace-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nresolver='3'\nmembers=['a','b']\n",
    )
    .unwrap();
    for member in ["a", "b"] {
        let dir = root.join(member);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("Cargo.toml"),format!("[package]\nname='{member}'\nversion='0.1.0'\nedition='2024'\n[lib]\npath='custom.rs'\n")).unwrap();
        fs::write(dir.join("custom.rs"), "pub fn ready()->bool{true}").unwrap();
    }
    fs::write(root.join("b/build.rs"), "compile_error!(\"must not run\");").unwrap();
    assert!(
        Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(&root)
            .status()
            .unwrap()
            .success()
    );
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rust2blood"))
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap()
    };
    let all = run(&["workspace", "."]);
    assert!(
        all.status.success(),
        "{}",
        String::from_utf8_lossy(&all.stderr)
    );
    let stdout = String::from_utf8(all.stdout).unwrap();
    assert!(stdout.contains("codex_packages.p_a"));
    assert!(!stdout.contains("codex_packages.p_b"));
    let one = run(&["package", ".", "a", "demo"]);
    assert!(one.status.success() && one.stdout.starts_with(b"namespace demo\n"));
    for name in ["b", "missing"] {
        let blocked = run(&["package", ".", name, "demo"]);
        assert!(!blocked.status.success() && blocked.stdout.is_empty());
    }
    let a = root.join("a");
    fs::create_dir(a.join("nested")).unwrap();
    fs::write(
        a.join("custom.rs"),
        "mod nested; pub use nested::enabled; #[cfg(test)] mod absent; pub fn always()->bool{true}",
    )
    .unwrap();
    fs::write(
        a.join("nested/mod.rs"),
        "mod check; pub use self::check::enabled;",
    )
    .unwrap();
    fs::write(
        a.join("nested/check.rs"),
        "use crate::always; pub fn enabled()->bool{always()}",
    )
    .unwrap();
    let linked = run(&["package", ".", "a", "demo"]);
    assert!(
        linked.status.success(),
        "{}",
        String::from_utf8_lossy(&linked.stderr)
    );
    let code = String::from_utf8(linked.stdout).unwrap();
    assert!(code.contains("pub fn enabled(") && code.contains("pub fn always("));
    for bad in [
        "pub fn always()->bool{false}",
        "use crate::missing; pub fn enabled()->bool{true}",
        "pub fn enabled()->bool{std::process::exit(2)}",
        "#[path=\"../../b/custom.rs\"] mod odd; pub fn enabled()->bool{true}",
    ] {
        fs::write(a.join("nested/check.rs"), bad).unwrap();
        let blocked = run(&["package", ".", "a", "demo"]);
        assert!(
            !blocked.status.success() && blocked.stdout.is_empty(),
            "{bad}"
        );
    }
    fs::remove_dir_all(root).unwrap();
}
