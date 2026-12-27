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
    print(
        "rustls ABI: original initializer linked, repeated installation and scheme check passed"
    )


if __name__ == "__main__":
    main(*sys.argv[1:])
