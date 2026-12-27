"""Build a translated provider caller and exercise its native backend offline."""

import argparse
import platform
import shutil
import subprocess
import tempfile
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("codex_rs", type=Path)
parser.add_argument("compiler", type=Path)
parser.add_argument("prefix", type=Path)
args = parser.parse_args()
here = Path(__file__).resolve().parent
prefix = args.prefix.resolve()
lib = next(
    path
    for path in (
        prefix / "lib",
        prefix / "lib64",
        prefix / "lib" / f"{platform.machine()}-linux-gnu",
    )
    if all((path / f"lib{name}.a").is_file() for name in ("ssl", "crypto"))
)
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    (root / "src").mkdir()
    (root / "provider/src").mkdir(parents=True)
    shutil.copyfile(
        args.codex_rs / "utils/rustls-provider/src/lib.rs", root / "provider/src/lib.rs"
    )
    (root / "Cargo.toml").write_text("""
[workspace]
members = ["provider"]
[package]
name = "probe"
version = "0.1.0"
edition = "2024"
[dependencies]
tls = { package = "codex-utils-rustls-provider", path = "provider" }
""")
    (root / "provider/Cargo.toml").write_text("""
[package]
name = "codex-utils-rustls-provider"
version = "0.1.0"
edition = "2024"
[dependencies]
rustls = { version = "=0.23.46", default-features = false, features = ["aws_lc_rs","std"] }
""")
    (root / "src/main.rs").write_text("""
use tls::ensure_rustls_crypto_provider as init;
fn main() {
    init();
    init();
    println!("initialized");
}
""")
    subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=root, check=True)

    def translate(workspace):
        return subprocess.check_output(
            [
                args.compiler.resolve(),
                "package",
                workspace,
                "codex-utils-rustls-provider",
                "binding",
                "--openssl-abi",
            ]
        )

    original = translate(args.codex_rs)
    if translate(root) != original or b"r2b_openssl_initialize" not in original:
        raise ValueError(
            "Staged provider differs from the production Cargo translation"
        )
    exe = root / "probe"
    build = [args.compiler.resolve(), "build", root, "probe", exe]
    for flags in [
        [],
        ["--openssl", root],
        ["--openssl", prefix, "--rustls-library", "other"],
    ]:
        bad = subprocess.run(build + flags, check=False, capture_output=True)
        if not bad.returncode or exe.exists():
            raise ValueError(
                "Unexpected acceptance of missing or conflicting TLS bindings"
            )
    provider = root / "provider/src/lib.rs"
    source = provider.read_text()
    provider.write_text(source.replace("ECDSA_NISTP521_SHA512", "UNSUPPORTED_SCHEME"))
    bad = subprocess.run(
        build + ["--openssl", prefix], check=False, capture_output=True
    )
    if (
        not bad.returncode
        or exe.exists()
        or b"unbound rustls signature scheme" not in bad.stderr
    ):
        raise ValueError("Unrecognized signature scheme was not rejected")
    provider.write_text(source)
    for flags in [[], ["--release"]]:
        subprocess.run(build + flags + ["--openssl", prefix], check=True)
        output = subprocess.check_output(
            [exe], env={"HOME": tmp, "PATH": tmp}, timeout=10
        )
        if output != b"initialized\n":
            raise ValueError("Unexpected initialization result")
        symbols = subprocess.check_output(["nm", exe])
        if b"r2b_rustls_" in symbols or b"r2b_openssl_initialize" not in symbols:
            raise ValueError("Unexpected linked TLS backend")
        print(f"Standalone provider {flags or ['dev']} {exe.stat().st_size} bytes")
        exe.unlink()
    check = root / "handshake"
    subprocess.run(
        [
            "cc",
            "-std=c11",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-pthread",
            "-I",
            prefix / "include",
            here / "provider.c",
            here / "handshake.c",
            lib / "libssl.a",
            lib / "libcrypto.a",
            "-ldl",
            "-o",
            check,
        ],
        check=True,
    )
    subprocess.run([check], timeout=15, check=True, env={"HOME": tmp, "PATH": tmp})
