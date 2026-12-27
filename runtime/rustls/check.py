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
        subprocess.run(["cargo", "--offline", *args], cwd=project, env=env, check=True)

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

        def expect_run(command, expected, status=0):
            subprocess.run(command, env=env, check=True)
            run = subprocess.run([dest], capture_output=True, check=False, timeout=10)
            if run.returncode != status or run.stdout != expected:
                raise ValueError(f"unexpected provider result {run!r}")
            dest.unlink()

        package = [
            compiler,
            "package",
            workspace,
            "codex-utils-rustls-provider",
            "binding",
        ]
        if (
            subprocess.run(
                package, check=False, capture_output=True, env=env
            ).returncode
            == 0
        ):
            raise ValueError("provider ABI was not explicitly enabled")
        if subprocess.check_output(package + ["--rustls-abi"], env=env) != code.stdout:
            raise ValueError("package translation differs from checked initializer")
        reject(build + ["--no-tls"])
        expect_run(build + flags, b"initialized\n")
        caller.write_text(
            'fn main(){ println!("early"); tls::ensure_rustls_crypto_provider(); println!("late"); }'
        )
        expect_run(build + flags, b"early\nlate\n")
        caller.write_text("fn main(){tls::ensure_rustls_crypto_provider(123);}")
        reject(build + flags)

        # Cross a renamed dependency edge and a private helper. An error must
        # interrupt the caller at the call site, after its first output.
        (workspace / "transport/src").mkdir(parents=True)
        transport = workspace / "transport/Cargo.toml"
        transport.write_text("""
[package]
name = "transport"
version = "0.1.0"
edition = "2024"
[dependencies]
provider = { package = "codex-utils-rustls-provider", path = "../provider" }
""")
        (workspace / "transport/src/lib.rs").write_text("""
use provider::ensure_rustls_crypto_provider as init;
struct Settings { enabled: bool }
impl Settings {
    fn setup(&self) -> bool {
        if self.enabled { init(); }
        self.enabled
    }
}
fn configure(enabled: bool)->bool {
    let config = Settings { enabled };
    config.setup()
}
pub fn ready(enabled: bool) -> bool { configure(enabled) }
""")
        (workspace / "Cargo.toml").write_text("""
[workspace]
members = ["provider", "transport"]
[package]
name = "caller"
version = "0.1.0"
edition = "2024"
[dependencies]
net = { package = "transport", path = "transport" }
""")
        subprocess.run(
            ["cargo", "generate-lockfile", "--offline"],
            cwd=workspace,
            env=env,
            check=True,
        )
        caller.write_text("""
use net::ready as prepare;
fn main() {
    let before = prepare(false);
    println!("before={before}");
    let after = prepare(true);
    println!("after={after}");
}
""")
        expect_run(build + ["--release"] + flags, b"before=false\nafter=true\n")
        # Test both error paths without changing any real provider settings.
        for present, status in [(0, 2), (1, 3)]:
            mock = Path(tmp) / f"mock{status}.a"
            subprocess.run(
                ["rustc", "-", "--crate-type=staticlib", "-o", mock],
                env=env,
                check=True,
                input=f"""
#[no_mangle] pub extern "C" fn r2b_rustls_install_aws_lc_once()->u8{{1}}
#[no_mangle] pub extern "C" fn r2b_rustls_has_default()->u8{{{present}}}
#[no_mangle] pub extern "C" fn r2b_rustls_supports(_:u16)->u8{{0}}
""",
                text=True,
            )
            expect_run(build + ["--rustls-library", mock], b"before=false\n", status)
    print(
        "rustls ABI: original initializer linked, direct and transitive calls, conditional initialization and error exits passed"
    )


if __name__ == "__main__":
    main(*sys.argv[1:])
