//! Build in a fresh sibling directory. Only publish the executable after Blood
//! succeeds, without replacing a destination created by a concurrent build.
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy)]
pub enum Tls<'a> {
    Auto,
    None,
    Rustls(&'a Path),
    OpenSsl(&'a Path),
}

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn stage(parent: &Path) -> io::Result<Stage> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    for n in 0..128 {
        let dir = parent.join(format!(".rust2blood-{}-{n}", std::process::id()));
        match builder.create(&dir) {
            Ok(()) => return Ok(Stage(dir)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate clean build directory",
    ))
}

fn compile(
    root: &Path,
    program: &crate::cargo::Output,
    destination: &Path,
    tls: Tls<'_>,
    release: bool,
) -> io::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("expected output file"))?;
    let stage = stage(parent)?;
    let manifest = if program.link == crate::cargo::Link::Bubblewrap {
        crate::cargo::bwrap::stage(root, &stage.0)?
    } else if let Tls::OpenSsl(prefix) = tls {
        crate::openssl::stage(&stage.0, prefix)?
    } else if let Tls::Rustls(path) = tls {
        let dir = stage.0.join("lib");
        fs::create_dir(&dir)?;
        if !path.is_file() {
            return Err(io::Error::other("expected rustls static archive"));
        }
        fs::copy(path, dir.join("libr2b_rustls.a"))?;
        include_str!("../runtime/rustls/probe/package.blood").replace("binding", "program")
    } else {
        "Package { name: \"program\", version: \"0.1.0\", entry: \"program.main\" }\n".to_owned()
    };
    let manifest = if program.uses_http {
        fs::write(
            stage.0.join("package.lock"),
            include_str!("../runtime/http/package.lock"),
        )?;
        fs::write(
            stage.0.join("workspace.blood"),
            include_str!("../runtime/http/workspace.blood"),
        )?;
        manifest.replacen("Package {", r#"Package {
    deps: [
        Dep { name: "http", source: .Blood, caps: [.Clock, .Fs, .Net, .Process, .Random, .Scheduler] }
        Dep { name: "tls", source: .Blood, caps: [.Fs] }
        Dep { name: "tls.io", source: .Blood, caps: [.Fs, .Net] }
    ]
"#, 1)
    } else {
        manifest
    };
    let manifest = if program.uses_pty {
        let symbols = include_str!("pty_symbols.json").trim();
        if manifest.contains("symbols: [") {
            manifest.replacen(
                "symbols: [",
                &format!("symbols: {}, ", &symbols[..symbols.len() - 1]),
                1,
            )
        } else {
            manifest.replacen(
                "Package {",
                &format!("Package {{\n    ffi: Ffi {{ symbols: {symbols} }}\n"),
                1,
            )
        }
    } else {
        manifest
    };
    fs::write(stage.0.join("package.blood"), manifest)?;
    fs::write(stage.0.join("main.blood"), &program.source)?;
    let mut command = Command::new("blood");
    command.arg("build");
    let proof = stage.0.join("objc-linked");
    if program.link == crate::cargo::Link::MacObjC {
        configure_objc(&mut command, &stage.0)?;
    }
    if release {
        command.args(["--release", "--opt", "3", "--lto", "thin"]);
        if cfg!(all(target_arch = "aarch64", target_os = "macos")) {
            command.args(["--target", "aarch64-apple-darwin"]);
        }
    }
    let status = command
        .args(["-o", "executable"])
        .current_dir(&stage.0)
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!("blood build failed ({status})")));
    }
    if program.link == crate::cargo::Link::MacObjC && !proof.is_file() {
        return Err(io::Error::other(
            "Blood did not link the executable with -ObjC",
        ));
    }
    fs::hard_link(stage.0.join("executable"), destination)
}
pub struct Target<'a> {
    pub binary: Option<&'a str>,
    pub modules: Option<(&'a str, &'a str)>,
}
pub fn run(
    root: &Path,
    name: &str,
    destination: &Path,
    target: Target,
    tls: Tls<'_>,
    binding: Option<crate::chartable::Binding>,
    release: bool,
) -> Result<(), String> {
    let backend = match tls {
        Tls::Auto => Some(crate::provider::Backend::Standalone),
        Tls::None => None,
        Tls::Rustls(_) => Some(crate::provider::Backend::Rustls),
        Tls::OpenSsl(_) => Some(crate::provider::Backend::OpenSsl),
    };
    let code = super::cargo::program(root, name, target.binary, target.modules, backend, binding)?;
    let prefix;
    let selected = match tls {
        Tls::Auto if code.uses_provider => {
            prefix = crate::openssl::discover().map_err(|e| e.to_string())?;
            eprintln!(
                "rust2blood: standalone TLS uses OpenSSL 3 at {}",
                prefix.display()
            );
            Tls::OpenSsl(&prefix)
        }
        Tls::Auto => Tls::None,
        other => other,
    };
    compile(root, &code, destination, selected, release)
        .map_err(|e| format!("cannot build {}: {e}", destination.display()))
}

// Blood's manifest supports a small set of ld_flags. For this one additional
// Cargo directive, route the final Darwin link through its Clang driver hook.
#[cfg(target_os = "macos")]
fn configure_objc(command: &mut Command, stage: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = stage.canonicalize()?;
    let driver = dir.join("clang-r2b");
    fs::write(&driver, include_str!("clang-objc.sh"))?;
    fs::set_permissions(&driver, fs::Permissions::from_mode(0o700))?;
    let clang = std::env::var_os("BLOOD_CC").unwrap_or_else(|| "/usr/bin/clang".into());
    command
        .env("R2B_CLANG", clang)
        .env("R2B_LINK_PROOF", dir.join("objc-linked"))
        .env("BLOOD_CC", driver)
        .env("BLOOD_DIRECT_LD", "0");
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn configure_objc(_: &mut Command, _: &Path) -> io::Result<()> {
    Err(io::Error::other(
        "a native Darwin compiler is required for -ObjC",
    ))
}
