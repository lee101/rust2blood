//! Build the standalone TLS backend using only an explicitly supplied OpenSSL 3 prefix.
use std::{fs, io, path::Path, process::Command};

pub fn stage(dir: &Path, prefix: &Path) -> io::Result<String> {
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
