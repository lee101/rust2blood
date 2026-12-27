//! Build the standalone TLS backend using a local OpenSSL 3 installation.
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

// Never search the input workspace, current directory, PATH or a package
// manager when choosing code to link. Other installations require an override.
pub fn discover() -> io::Result<PathBuf> {
    if let Some(value) = std::env::var_os("R2B_OPENSSL_PREFIX") {
        let prefix = PathBuf::from(value);
        if !prefix.is_absolute() {
            return Err(io::Error::other(
                "R2B_OPENSSL_PREFIX must be an absolute installation path",
            ));
        }
        installation(&prefix)?;
        return Ok(prefix);
    }
    let candidates: &[&str] = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        &["/opt/homebrew/opt/openssl@3"]
    } else if cfg!(target_os = "macos") {
        &["/usr/local/opt/openssl@3"]
    } else if cfg!(target_os = "linux") {
        &["/usr"]
    } else {
        &[]
    };
    candidates.iter().map(PathBuf::from).find(|p|installation(p).is_ok())
        .ok_or_else(||io::Error::other("standalone TLS needs OpenSSL 3 headers and static archives. Use --openssl PREFIX or --rustls-library ARCHIVE"))
}

fn installation(prefix: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let prefix = prefix.canonicalize()?;
    let headers = prefix.join("include");
    if !headers.join("openssl/ssl.h").is_file() {
        return Err(io::Error::other("missing OpenSSL headers"));
    }
    let mut dirs = vec![prefix.join("lib"), prefix.join("lib64")];
    if cfg!(target_os = "linux") {
        let arch = std::env::consts::ARCH;
        dirs.push(prefix.join(format!("lib/{arch}-linux-gnu")));
    }
    let lib = dirs
        .into_iter()
        .find(|d| d.join("libssl.a").is_file() && d.join("libcrypto.a").is_file())
        .ok_or_else(|| io::Error::other("missing static libssl and libcrypto archives"))?;
    Ok((headers, lib))
}

/// Materialize a runtime package for already emitted workspace source.
/// Never reuse an existing directory, including a symlink or an empty tree.
pub fn package(dir: &Path, name: &str, prefix: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    let result = stage(dir, prefix).and_then(|manifest| {
        fs::write(dir.join("package.blood"), manifest.replace("program", name))
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(dir);
    }
    result
}

pub fn stage(dir: &Path, prefix: &Path) -> io::Result<String> {
    let (headers, lib) = installation(prefix)?;
    let out = dir.join("lib");
    fs::create_dir(&out)?;
    for name in ["ssl", "crypto"] {
        fs::copy(
            lib.join(format!("lib{name}.a")),
            out.join(format!("libr2b_{name}.a")),
        )?;
    }
    fs::write(
        dir.join("provider.c"),
        include_str!("../runtime/openssl/provider.c"),
    )?;
    let status = Command::new("cc")
        .current_dir(dir)
        .args(["-std=c11", "-O2", "-fPIC", "-pthread", "-I"])
        .arg(headers)
        .args(["-c", "provider.c", "-o", "provider.o"])
        .status()?;
    if !status.success() {
        return Err(io::Error::other("OpenSSL provider compilation failed"));
    }
    if !Command::new("ar")
        .current_dir(dir)
        .args(["rcs", "lib/libr2b_openssl.a", "provider.o"])
        .status()?
        .success()
    {
        return Err(io::Error::other("OpenSSL provider archive creation failed"));
    }
    Ok(r#"Package {
    name: "program"
    version: "0.1.0"
    entry: "program.main"
    ffi: Ffi {
        symbols: ["r2b_openssl_initialize", "r2b_openssl_supports"]
        common: Link { lib_dirs: ["lib"], libs: ["r2b_openssl", "r2b_ssl", "r2b_crypto"] }
        linux: Link { libs: ["dl", "pthread"] }
    }
}
"#
    .into())
}
