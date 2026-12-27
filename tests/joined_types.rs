use std::process::Command;

#[test]
fn production_modules_link_only_declared_types_and_preserve_defaults() {
    let dir = std::env::temp_dir().join(format!("rust2blood-join-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let source = dir.join("stream.rs");
    std::fs::write(
        &source,
        r#"
        use crate::Sink;
        const MARKER:&str="start";
        #[derive(Default)]
        struct State { sink:Sink, enabled:bool }
        impl State {
            fn new(enabled:bool)->Self { Self {enabled, ..Self::default()} }
            fn start(&mut self) { self.sink.push_str(MARKER); }
        }
        #[cfg(test)] mod tests { fn ignored() { panic!() } }
    "#,
    )
    .unwrap();
    let run = |provider: &str| {
        Command::new(env!("CARGO_BIN_EXE_rust2blood"))
            .args(["types", "probe", "--native-default", provider, "--module"])
            .arg(&source)
            .output()
            .unwrap()
    };
    let result = run("Sink");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let code = String::from_utf8(result.stdout).unwrap();
    assert!(code.contains(r#"v_self.sink.push_str("start")"#));
    assert!(code.contains("pub sink: Sink"));
    assert!(!code.contains("ignored"));
    assert!(!run("Other").status.success());
    for unsupported in [
        "use crate::Missing;",
        "use crate::Sink as Alias;",
        "pub use crate::Sink;",
        "#[cfg(unix)] mod platform {}",
        "const A:&str=\"a\"; const A:&str=\"b\";",
    ] {
        std::fs::write(&source, unsupported).unwrap();
        let rejected = run("Sink");
        assert!(
            !rejected.status.success() && rejected.stdout.is_empty(),
            "{unsupported}"
        );
    }
    std::fs::remove_file(source).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn bind_only_selected_receivers_and_imports() {
    let dir = std::env::temp_dir().join(format!(
        "rust2blood-explicit-methods-{}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let owner = dir.join("native.rs");
    let caller = dir.join("caller.rs");
    std::fs::write(&owner, "struct Line { value:usize }").unwrap();
    let run = |module: &str, method: &str| {
        std::fs::write(&caller,format!("use crate::{module}::Line; struct Outer {{ line:Line }} impl Outer {{ fn step(&mut self){{self.line.advance();}} }}")).unwrap();
        Command::new(env!("CARGO_BIN_EXE_rust2blood"))
            .args(["types", "demo", "--module"])
            .arg(&caller)
            .arg(&owner)
            .args(["Line", "--native-method", method])
            .output()
            .unwrap()
    };
    let good = run("native", "Line::advance");
    assert!(
        good.status.success(),
        "{}",
        String::from_utf8_lossy(&good.stderr)
    );
    assert!(
        String::from_utf8(good.stdout)
            .unwrap()
            .contains("v_self.line.advance()")
    );
    for (module, method) in [
        ("missing", "Line::advance"),
        ("native", "Other::advance"),
        ("native", "Outer::advance"),
        ("native", "Outer::step"),
        ("native", "Line::other"),
    ] {
        let out = run(module, method);
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{module} {method}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
