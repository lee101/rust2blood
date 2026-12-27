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

#[test]
fn transitive_path_calls_follow_cargo_aliases_and_fail_closed() {
    let root = std::env::temp_dir().join(format!("r2b-links-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nresolver='3'\nmembers=['client','middle','leaf-lib','inactive']\n",
    )
    .unwrap();
    for (name, deps, code) in [
        (
            "client",
            "[target.'cfg(all())'.dependencies]\nrenamed={package='middle',path='../middle'}\n[target.'cfg(any())'.dependencies]\ninactive={path='../inactive'}",
            "use renamed::check as run_check; pub fn ready()->bool{run_check(true)}",
        ),
        (
            "middle",
            "leaf-lib={path='../leaf-lib'}",
            "pub fn check(x:bool)->bool{leaf_lib::enabled(x)}",
        ),
        ("leaf-lib", "", "pub fn enabled(x:bool)->bool{x}"),
        ("inactive", "", "compile_error!(\"unreachable\");"),
    ] {
        let dir = root.join(name);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("Cargo.toml"),format!("[package]\nname='{name}'\nversion='0.1.0'\nedition='2024'\n[dependencies]\n{deps}\n")).unwrap();
        fs::write(dir.join("src/lib.rs"), code).unwrap();
    }
    assert!(
        Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(&root)
            .status()
            .unwrap()
            .success()
    );
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_rust2blood"))
            .args(["package", ".", "client", "demo"])
            .current_dir(&root)
            .output()
            .unwrap()
    };
    // Cargo only selects the library when this package is a dependency.
    fs::write(
        root.join("leaf-lib/src/main.rs"),
        "compile_error!(\"unselected binary\");",
    )
    .unwrap();
    let whole = Command::new(env!("CARGO_BIN_EXE_rust2blood"))
        .args(["package", ".", "leaf-lib", "leaf"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(!whole.status.success() && whole.stdout.is_empty());
    let out = run();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let code = String::from_utf8(out.stdout).unwrap();
    assert!(
        code.contains("codex_packages.p_middle.check(true)")
            && code.contains("codex_packages.p_leaf_lib.enabled(v_x)"),
        "{code}"
    );
    assert_eq!(code.matches("pub fn enabled(").count(), 1);
    if std::env::var_os("R2B_BLOOD_TEST").is_some() {
        fs::write(
            root.join("package.blood"),
            "Package { name: \"demo\", version: \"0.1.0\", caps: [] }\n",
        )
        .unwrap();
        fs::write(
            root.join("lib.blood"),
            format!("{code}\ntest \"call\" {{ assert ready() }}\n"),
        )
        .unwrap();
        assert!(
            Command::new("blood")
                .arg("test")
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
    }
    fs::rename(
        root.join("client/src/lib.rs"),
        root.join("client/src/main.rs"),
    )
    .unwrap();
    fs::write(
        root.join("client/src/main.rs"),
        r#"
        use renamed::check as run_check;
        fn main(){
            let answer=run_check(true);
            print!("猫: ");
            println!("ready={answer}");
            eprintln!("diagnostic");
        }
    "#,
    )
    .unwrap();
    let out = run();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    if std::env::var_os("R2B_BLOOD_TEST").is_some() {
        fs::write(
            root.join("package.blood"),
            r#"Package { name: "demo", version: "0.1.0", entry: "demo.main" }"#,
        )
        .unwrap();
        fs::write(root.join("lib.blood"), out.stdout).unwrap();
        let original = Command::new("cargo")
            .args([
                "run",
                "--offline",
                "--quiet",
                "--locked",
                "-p",
                "client",
                "--target-dir",
                "target",
            ])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(
            original.status.success(),
            "{}",
            String::from_utf8_lossy(&original.stderr)
        );
        let compile = || {
            Command::new(env!("CARGO_BIN_EXE_rust2blood"))
                .args(["build", ".", "client", "translated"])
                .current_dir(&root)
                .output()
                .unwrap()
        };
        let build = compile();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        assert!(!compile().status.success());
        assert!(!fs::read_dir(&root).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".rust2blood-")
        }));
        let actual = Command::new(root.join("translated")).output().unwrap();
        assert_eq!(actual.status.code(), original.status.code());
        assert_eq!(actual.stdout, original.stdout);
        assert_eq!(actual.stderr, original.stderr);
    }
    for bad in [
        "fn enabled(x:bool)->bool{x}",
        "pub fn enabled()->bool{true}",
        "pub fn other()->bool{false}",
    ] {
        fs::write(root.join("leaf-lib/src/lib.rs"), bad).unwrap();
        let out = run();
        assert!(!out.status.success() && out.stdout.is_empty(), "{bad}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn selected_binary_links_its_own_library_and_skips_helper_binary() {
    let dir = std::env::temp_dir().join(format!("r2b-mixed-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::create_dir_all(dir.join("src/bin")).unwrap();
    let manifest =
        "[package]\nname='mixed'\nversion='0.1.0'\nedition='2024'\n[lib]\nname='renamed_lib'\n";
    fs::write(dir.join("Cargo.toml"), manifest).unwrap();
    fs::write(dir.join("src/lib.rs"), "pub fn ready()->bool{true}").unwrap();
    fs::write(
        dir.join("src/bin/helper.rs"),
        "compile_error!(\"unselected\");",
    )
    .unwrap();
    fs::write(
        dir.join("src/main.rs"),
        r#"use renamed_lib::ready;
        fn main(){let ok=ready();println!("ready={ok}");}"#,
    )
    .unwrap();
    assert!(
        Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(&dir)
            .status()
            .unwrap()
            .success()
    );
    let compile = || {
        Command::new(env!("CARGO_BIN_EXE_rust2blood"))
            .args(["build", ".", "mixed", "out", "--release"])
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    let missing = compile();
    assert!(
        !missing.status.success()
            && String::from_utf8_lossy(&missing.stderr).contains("default-run")
    );
    assert!(!dir.join("out").exists());
    fs::write(
        dir.join("Cargo.toml"),
        manifest.replace("[lib]", "default-run='mixed'\n[lib]"),
    )
    .unwrap();
    if std::env::var_os("R2B_BLOOD_TEST").is_some() {
        let result = compile();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let actual = Command::new(dir.join("out")).output().unwrap();
        assert!(actual.status.success());
        assert_eq!(actual.stdout, b"ready=true\n");
        fs::remove_file(dir.join("out")).unwrap();
    }
    fs::write(dir.join("src/lib.rs"), "compile_error!(\"required\");").unwrap();
    let failed = compile();
    assert!(!failed.status.success() && !dir.join("out").exists());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("mixed library"));
    fs::remove_dir_all(dir).unwrap();
}
