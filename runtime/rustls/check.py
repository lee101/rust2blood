"""Compile the original initializer into a temporary Blood program with rustls."""

import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


def main(source, compiler):
    project = Path(__file__).resolve().parent
    env = {
        **os.environ,
        "CARGO_TARGET_DIR": str(project / "target"),
        "RUSTC_WRAPPER": "",
    }
    if sys.platform == "darwin":
        env["MACOSX_DEPLOYMENT_TARGET"] = "15.0"

    def cargo(*args):
        subprocess.run(["cargo", *args], cwd=project, env=env, check=True)

    cargo("test", "--locked")
    cargo("clippy", "--locked", "--all-targets", "--", "-D", "warnings")
    cargo("build", "--release", "--locked")
    with tempfile.TemporaryDirectory() as tmp:
        stage = Path(tmp) / "probe"
        shutil.copytree(project / "probe", stage)
        (stage / "lib").mkdir()
        shutil.copy2(project / "target/release/libr2b_rustls.a", stage / "lib")

        def translate(path):
            return subprocess.run(
                [compiler, "provider", path, "binding"],
                capture_output=True,
                check=False,
            )

        rust = Path(source)
        original = rust.read_text()
        for token, substitute in [
            ("install_default()", "ignore()"),
            ("is_err()", "is_ok()"),
            ("assert!(", "debug_assert!("),
            ("ECDSA_NISTP521_SHA512", "UNBOUND"),
        ]:
            altered = original.replace(token, substitute)
            if altered == original:
                raise ValueError(f"missing reference token {token}")
            scratch = stage / "altered.rs"
            scratch.write_text(altered)
            blocked = translate(scratch)
            if blocked.returncode == 0 or blocked.stdout:
                raise ValueError(f"unexpected lowering after changing {token}")
        code = translate(rust)
        code.check_returncode()
        (stage / "provider.blood").write_bytes(code.stdout)
        for command in [
            ["blood", "check"],
            ["blood", "test"],
            ["blood", "build", "-o", "verify"],
            ["./verify"],
        ]:
            subprocess.run(command, cwd=stage, env=env, check=True)
        workspace = Path(tmp) / "caller"
        (workspace / "src").mkdir(parents=True)
        (workspace / "provider/src").mkdir(parents=True)
        (workspace / "provider/src/lib.rs").write_text(original)
        (workspace / "Cargo.toml").write_text("""
[workspace]
members = ["provider"]
[package]
name = "caller"
version = "0.1.0"
edition = "2024"
[dependencies]
tls = { package = "codex-utils-rustls-provider", path = "provider" }
""")
        (workspace / "provider/Cargo.toml").write_text("""
[package]
name = "codex-utils-rustls-provider"
version = "0.1.0"
edition = "2024"
[dependencies]
rustls = { version = "=0.23.46", default-features = false, features = ["aws_lc_rs","std"] }
""")
        caller = workspace / "src/main.rs"
        caller.write_text(
            'use tls::ensure_rustls_crypto_provider as init; fn main(){ init(); println!("initialized"); }'
        )
        subprocess.run(
            ["cargo", "generate-lockfile", "--offline"],
            cwd=workspace,
            check=True,
            env=env,
        )
        dest = workspace / "compiled"
        build = [compiler, "build", workspace, "caller", dest]
        flags = ["--rustls-library", project / "target/release/libr2b_rustls.a"]

        def reject(command):
            result = subprocess.run(command, check=False, capture_output=True, env=env)
            if result.returncode == 0 or dest.exists():
                raise ValueError("unexpected build success")

        reject(build)
        subprocess.run(build + flags, env=env, check=True)
        if subprocess.check_output([dest]) != b"initialized\n":
            raise ValueError("missing provider consumer output")
        dest.unlink()
        caller.write_text(
            'fn main(){ println!("early"); tls::ensure_rustls_crypto_provider(); }'
        )
        reject(build + flags)
    print(
        "rustls ABI: original initializer linked, repeated installation and scheme check passed"
    )


if __name__ == "__main__":
    main(*sys.argv[1:])
