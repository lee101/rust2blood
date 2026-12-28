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
        let graph = run(&["libraries", ".", "a", name]);
        assert!(!graph.status.success() && graph.stdout.is_empty());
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
    fs::write(
        a.join("nested/mod.rs"),
        "pub use check::enabled; mod check;",
    )
    .unwrap();
    let relative = run(&["package", ".", "a", "demo"]);
    assert!(
        relative.status.success(),
        "{}",
        String::from_utf8_lossy(&relative.stderr)
    );
    assert_eq!(relative.stdout, code.as_bytes());
    let manifest = a.join("Cargo.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, original.replace("2024", "2015")).unwrap();
    let legacy = run(&["package", ".", "a", "demo"]);
    assert!(!legacy.status.success() && legacy.stdout.is_empty());
    fs::write(&manifest, original).unwrap();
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
    let graph = Command::new(env!("CARGO_BIN_EXE_rust2blood"))
        .args(["libraries", ".", "client", "middle", "client"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        graph.status.success(),
        "{}",
        String::from_utf8_lossy(&graph.stderr)
    );
    let units: Vec<serde_json::Value> = serde_json::from_slice(&graph.stdout).unwrap();
    assert_eq!(units.len(), 3);
    assert_eq!(units[0]["namespace"], "leaf_lib");
    assert_eq!(units[1]["dependencies"], serde_json::json!(["leaf_lib"]));
    assert_eq!(units[2]["dependencies"], serde_json::json!(["middle"]));
    assert!(
        units[2]["source"]
            .as_str()
            .unwrap()
            .contains("middle.check(true)")
    );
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

#[test]
fn full_package_links_every_binary_and_commits_only_after_all_succeed() {
    let root = std::env::temp_dir().join(format!("r2b-targets-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(root.join("src/bin")).unwrap();
    fs::create_dir_all(root.join("shared/src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        r#"
[workspace]
members=["shared"]
resolver="3"
[package]
name="client"
edition="2024"
version="0.1.0"
default-run="client"
[lib]
name="client_api"
[dependencies]
shared={path="shared"}
"#,
    )
    .unwrap();
    fs::write(
        root.join("shared/Cargo.toml"),
        "[package]\nname='shared'\nversion='0.1.0'\nedition='2024'\n[lib]\nname='other_api'\n",
    )
    .unwrap();
    fs::write(
        root.join("shared/src/lib.rs"),
        "pub fn answer()->bool{true}",
    )
    .unwrap();
    fs::write(
        root.join("src/lib.rs"),
        "pub fn call()->bool{other_api::answer()}",
    )
    .unwrap();
    fs::write(
        root.join("src/main.rs"),
        r#"fn main(){let v=client_api::call();println!("client={v}");}"#,
    )
    .unwrap();
    let helper = root.join("src/bin/client-info.rs");
    fs::write(
        &helper,
        r#"use client_api::call as get; fn main(){let v=get();eprintln!("info={v}");}"#,
    )
    .unwrap();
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
    let package = || run(&["package", ".", "client", "demo"]);
    let result = package();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let code = String::from_utf8(result.stdout).unwrap();
    for ns in [
        "demo",
        "demo.bin_client",
        "demo.bin_client_info",
        "codex_packages.p_shared",
    ] {
        assert_eq!(
            code.matches(&format!("namespace {ns}\n")).count(),
            1,
            "{code}"
        );
    }
    assert_eq!(code.matches("pub fn main(").count(), 2);
    assert_eq!(code.matches("demo.call()").count(), 2);
    assert!(
        !run(&["build", ".", "client", "out", "--bin", "absent"])
            .status
            .success()
    );
    assert!(!root.join("out").exists());
    if std::env::var_os("R2B_BLOOD_TEST").is_some() {
        fs::write(root.join("sources.blood"), code).unwrap();
        for bin in ["client", "client-info"] {
            let entry = bin.replace('-', "_");
            fs::write(root.join("package.blood"),format!(r#"Package {{ name: "demo", version: "0.1.0", entry: "demo.bin_{entry}.main" }}"#)).unwrap();
            let expected = Command::new("cargo")
                .args([
                    "run",
                    "--offline",
                    "--locked",
                    "--quiet",
                    "-p",
                    "client",
                    "--bin",
                    bin,
                ])
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(
                expected.status.success(),
                "{}",
                String::from_utf8_lossy(&expected.stderr)
            );
            let together = Command::new("blood")
                .args(["build", "-o", "combined"])
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(
                together.status.success(),
                "{}",
                String::from_utf8_lossy(&together.stderr)
            );
            let separate = run(&["build", ".", "client", "single", "--bin", bin]);
            assert!(
                separate.status.success(),
                "{}",
                String::from_utf8_lossy(&separate.stderr)
            );
            for name in ["combined", "single"] {
                let actual = Command::new(root.join(name)).output().unwrap();
                assert_eq!(actual, expected);
                fs::remove_file(root.join(name)).unwrap();
            }
        }
    }
    for bad in [
        "compile_error!(\"broken\");",
        "fn helper(){}",
        "fn main(){let x=client_api::missing();}",
    ] {
        fs::write(&helper, bad).unwrap();
        let failed = package();
        assert!(!failed.status.success() && failed.stdout.is_empty());
        assert!(String::from_utf8_lossy(&failed.stderr).contains("binary client-info"));
        let scan = run(&["workspace", "."]);
        assert!(scan.status.success());
        let code = String::from_utf8(scan.stdout).unwrap();
        assert!(code.contains("p_shared") && !code.contains("p_client"));
        assert!(String::from_utf8_lossy(&scan.stderr).contains("unsupported\tclient\t"));
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn darwin_linker_directive_reaches_only_final_binary_link() {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os("R2B_BLOOD_TEST").is_none() {
        return;
    }
    let root = std::env::temp_dir().join(format!("r2b darwin {}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='objc-check'\nedition='2024'\nversion='0.1.0'\n",
    )
    .unwrap();
    fs::write(
        root.join("src/main.rs"),
        r#"fn main(){println!("linked");}"#,
    )
    .unwrap();
    let script = r#"fn main(){if std::env::var("CARGO_CFG_TARGET_OS").as_deref()==Ok("macos"){println!("cargo:rustc-link-arg=-ObjC");}}"#;
    fs::write(root.join("build.rs"), script).unwrap();
    let recorder = root.join("clang-recorder");
    fs::write(
        &recorder,
        r#"#!/bin/sh
for arg do
    if [ "$arg" = "-ObjC" ]; then
        printf '%s\n' "$*" >> "$R2B_TEST_LOG"
    fi
done
exec /usr/bin/clang "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&recorder, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(&root)
            .status()
            .unwrap()
            .success()
    );
    let log = root.join("links");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rust2blood"))
            .args(args)
            .env("BLOOD_CC", &recorder)
            .env("R2B_TEST_LOG", &log)
            .current_dir(&root)
            .output()
            .unwrap()
    };
    let source = run(&["package", ".", "objc-check", "app"]);
    assert!(!source.status.success() && source.stdout.is_empty());
    for flags in [vec![], vec!["--release"]] {
        let mut args = vec!["build", ".", "objc-check", "out"];
        args.extend(flags);
        let compiled = run(&args);
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        let linked = fs::read_to_string(&log).unwrap();
        assert_eq!(linked.lines().count(), 1);
        assert!(linked.contains("executable") && !linked.contains(" -c "));
        let out = Command::new(root.join("out")).output().unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"linked\n");
        fs::remove_file(root.join("out")).unwrap();
        fs::remove_file(&log).unwrap();
    }
    fs::write(root.join("build.rs"), script.replace("-ObjC", "-all_load")).unwrap();
    let failed = run(&["build", ".", "objc-check", "out"]);
    assert!(!failed.status.success() && !root.join("out").exists() && !log.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cargo_target_env_binding_is_local_and_cannot_read_host_overrides() {
    let root = std::env::temp_dir().join(format!("r2b-env-{}", std::process::id()));
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='target-probe'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    let script = r#"fn main()->Result<(),std::env::VarError>{
        let triple=std::env::var("TARGET")?;
        println!("cargo:rustc-env=PROBE_TARGET={triple}");
        println!("cargo:rerun-if-changed=build.rs");
        Ok(())
    }"#;
    fs::write(root.join("build.rs"), script).unwrap();
    fs::write(
        root.join("src/lib.rs"),
        r#"pub fn target_name()->&'static str{env!("PROBE_TARGET")}"#,
    )
    .unwrap();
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
            .args(["package", ".", "target-probe", "probe"])
            .env("PROBE_TARGET", "spoofed")
            .current_dir(&root)
            .output()
            .unwrap()
    };
    let output = run();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let triple = Command::new("rustc")
        .args(["--print", "host-tuple"])
        .output()
        .unwrap();
    let source = String::from_utf8(output.stdout).unwrap();
    assert!(
        source.contains(String::from_utf8_lossy(&triple.stdout).trim())
            && !source.contains("spoofed")
    );
    for other in [
        script.replace("PROBE_TARGET", "DIFFERENT"),
        script.replace(
            "Ok(())",
            r#"std::fs::write("executed", "no").unwrap();Ok(())"#,
        ),
    ] {
        fs::write(root.join("build.rs"), other).unwrap();
        let fail = run();
        assert!(
            !fail.status.success() && fail.stdout.is_empty() && !root.join("executed").exists()
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn selected_modules_are_explicit_private_by_default_and_executable_only() {
    let root = std::env::temp_dir().join(format!("r2b-modules-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for name in ["caller", "engine", "unavailable"] {
        fs::create_dir_all(root.join(name).join("src")).unwrap();
    }
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nresolver='3'\nmembers=['caller','engine','unavailable']\n",
    )
    .unwrap();
    for (name, deps) in [
        ("caller", "api={package='engine',path='../engine'}"),
        ("engine", "unavailable={path='../unavailable'}"),
        ("unavailable", ""),
    ] {
        fs::write(root.join(name).join("Cargo.toml"),format!("[package]\nname='{name}'\nversion='0.1.0'\nedition='2024'\n[dependencies]\n{deps}\n")).unwrap();
    }
    fs::write(
        root.join("unavailable/src/lib.rs"),
        "compile_error!(\"unavailable\");",
    )
    .unwrap();
    let library = root.join("engine/src/lib.rs");
    let caller = root.join("caller/src/main.rs");
    let child = root.join("engine/src/protocol.rs");
    let declaration =
        "mod protocol; pub use crate::protocol::HEADER as FIELD; pub use protocol::valid as check;";
    fs::write(&library, declaration).unwrap();
    fs::write(&child,r#"pub const HEADER:&str="agent"; pub fn valid(s:&str)->bool{s=="agent"} pub fn hidden()->bool{true}"#).unwrap();
    let main = r#"use api::FIELD as NAME; use api::check as valid; fn main(){let a=valid(NAME);let b=api::FIELD;println!("{a} {b}");}"#;
    fs::write(&caller, main).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rust2blood"))
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap()
    };
    let select = [
        "build",
        ".",
        "caller",
        "./exe",
        "--modules",
        "engine",
        "protocol",
    ];
    let reject = |args: &[&str], reason: &str| {
        let result = run(args);
        let err = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success()
                && result.stdout.is_empty()
                && !root.join("exe").exists()
                && err.contains(reason),
            "{args:?}: {err}"
        );
    };
    reject(&["build", ".", "caller", "./exe"], "unavailable");
    reject(&["libraries", ".", "engine"], "unavailable");
    reject(&["package", ".", "engine", "demo"], "unavailable");
    reject(
        &[
            "build",
            ".",
            "caller",
            "./exe",
            "--modules",
            "engine",
            "protocol,protocol",
        ],
        "duplicate module",
    );
    reject(
        &[
            "build",
            ".",
            "caller",
            "./exe",
            "--modules",
            "caller",
            "protocol",
        ],
        "executable dependency",
    );
    for name in ["HEADER", "hidden", "valid"] {
        fs::write(&caller, format!("use api::{name};fn main(){{}}")).unwrap();
        reject(&select, "missing public dependency");
    }
    fs::write(&caller, "use api::FIELD as x; fn main(){let x=true;}").unwrap();
    reject(&select, "shadowed constant");
    fs::write(&caller, main).unwrap();
    fs::write(&library, format!("#[path=\"other.rs\"] {declaration}")).unwrap();
    reject(&select, "redirected module");
    fs::write(
        &library,
        format!(r#"compile_error!("stop"); {declaration}"#),
    )
    .unwrap();
    reject(&select, "crate root macro");
    fs::write(&library, declaration).unwrap();
    fs::write(root.join("engine/build.rs"), "fn main(){}").unwrap();
    reject(&select, "build scripts");
    fs::remove_file(root.join("engine/build.rs")).unwrap();
    if std::env::var_os("R2B_BLOOD_TEST").is_some() {
        let linked = run(&select);
        assert!(
            linked.status.success(),
            "{}",
            String::from_utf8_lossy(&linked.stderr)
        );
        assert_eq!(
            Command::new(root.join("exe")).output().unwrap().stdout,
            b"true agent\n"
        );
        fs::remove_file(root.join("exe")).unwrap();
    }
    fs::write(
        root.join("engine/Cargo.toml"),
        "[package]\nname='engine'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    for (source, expected) in [
        ("pub const FIELD: &str = \"alice\";", b"alice\n".as_slice()),
        (
            "pub const FIELD: &str = include_str!(\"field.txt\");",
            b"bob\n".as_slice(),
        ),
    ] {
        fs::write(root.join("engine/src/field.txt"), "bob").unwrap();
        fs::write(&library, source).unwrap();
        fs::write(
            &caller,
            r#"fn main(){let field=api::FIELD; println!("{field}");}"#,
        )
        .unwrap();
        let result = run(&["package", ".", "caller", "demo"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        if std::env::var_os("R2B_BLOOD_TEST").is_some() {
            let result = run(&["build", ".", "caller", "./exe"]);
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert_eq!(
                Command::new(root.join("exe")).output().unwrap().stdout,
                expected
            );
            fs::remove_file(root.join("exe")).unwrap();
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn http_library_fails_atomically_after_reading_headers() {
    let root = std::env::temp_dir().join(format!("r2b-http-{}", std::process::id()));
    let src = root.join("http-client/src");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        src.join("openai_headers.rs"),
        "pub const NAME: &str = \"name\";",
    )
    .unwrap();
    for namespace in ["client", "bad.name"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rust2blood"))
            .arg("http-library")
            .arg(&root)
            .arg(namespace)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    fs::remove_dir_all(root).unwrap();
}
