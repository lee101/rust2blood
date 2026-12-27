//! Build in a fresh sibling directory. Only publish the executable after Blood
//! succeeds, without replacing a destination created by a concurrent build.
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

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
    source: &str,
    destination: &Path,
    archive: Option<&Path>,
    release: bool,
) -> io::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("expected output file"))?;
    let stage = stage(parent)?;
    let manifest = if let Some(path) = archive {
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
    fs::write(stage.0.join("package.blood"), manifest)?;
    fs::write(stage.0.join("main.blood"), source)?;
    let mut command = Command::new("blood");
    command.arg("build");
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
    fs::hard_link(stage.0.join("executable"), destination)
}
pub fn run(
    root: &Path,
    name: &str,
    destination: &Path,
    archive: Option<&Path>,
    binding: Option<crate::chartable::Binding>,
    release: bool,
) -> Result<(), String> {
    let code = super::cargo::program(root, name, archive.is_some(), binding)?;
    compile(&code, destination, archive, release)
        .map_err(|e| format!("cannot build {}: {e}", destination.display()))
}
