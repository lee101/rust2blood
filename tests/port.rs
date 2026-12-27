use std::process::Command;
#[test]
fn port_emits_only_selected_functions_or_nothing() {
    let d = std::env::temp_dir().join(format!("rust2blood-test-{}", std::process::id()));
    std::fs::create_dir(&d).unwrap();
    std::fs::write(d.join("first.rs"), "fn a()->bool{true} async fn b(){}").unwrap();
    let run = |manifest: &str| {
        std::fs::write(d.join("port.tsv"), manifest).unwrap();
        Command::new(env!("CARGO_BIN_EXE_rust2blood"))
            .current_dir(&d)
            .args(["port", ".", "port.tsv", "demo"])
            .output()
            .unwrap()
    };
    let ok = run("first.rs\ta");
    assert!(ok.status.success());
    assert!(
        String::from_utf8(ok.stdout)
            .unwrap()
            .contains("namespace demo.first\n\npub fn a")
    );
    for bad in [
        "first.rs\ta\nfirst.rs\tb",
        "first.rs\ta\nfirst.rs\ta",
        "../outside.rs\ta",
        "first.rs\tmissing",
        "",
    ] {
        let r = run(bad);
        assert!(!r.status.success() && r.stdout.is_empty());
    }
    std::fs::remove_dir_all(d).unwrap();
}
