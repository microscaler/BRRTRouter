"""Host-aware build: cargo/cross/zigbuild, multi-arch (amd64, arm64, arm7), for any BRRTRouter workspace."""

from __future__ import annotations

import os
import platform
import subprocess
import sys
from pathlib import Path
from typing import Dict, List, Optional

from brrtrouter_tooling.helpers import resolve_cargo_impl_package_name

ARCH_TARGETS: Dict[str, str] = {
    "amd64": "x86_64-unknown-linux-musl",
    "arm64": "aarch64-unknown-linux-musl",
    "arm7": "armv7-unknown-linux-musleabihf",
}


def detect_host_architecture() -> str:
    """Return amd64, arm64, arm7, or amd64 fallback for unknown."""
    machine = platform.machine().lower()
    if machine in ("x86_64", "amd64"):
        return "amd64"
    if machine in ("arm64", "aarch64"):
        return "arm64"
    if machine in ("armv7l", "armv7"):
        return "arm7"
    return "amd64"


def should_use_zigbuild() -> bool:
    """True on Darwin or Linux non-x86_64 (cross-compile)."""
    os_name = platform.system()
    arch = platform.machine()
    return os_name == "Darwin" or (os_name == "Linux" and arch != "x86_64")


def should_use_cross() -> bool:
    """True if BRRTROUTER_USE_CROSS=1 (older names read with a deprecation warning)."""
    from brrtrouter_tooling.workspace.legacy_env import env_flag

    return env_flag("BRRTROUTER_USE_CROSS")


def _install_rust_target(rust_target: str) -> bool:
    try:
        r = subprocess.run(
            ["rustup", "target", "list", "--installed"],
            capture_output=True,
            text=True,
            check=True,
        )
        if rust_target in r.stdout:
            return True
        print(f"📦 Installing Rust target: {rust_target}")
        subprocess.run(["rustup", "target", "add", rust_target], check=True)
        return True
    except (subprocess.CalledProcessError, FileNotFoundError) as e:
        print(f"❌ Error: {e}", file=sys.stderr)
        return False


def _get_cargo_env(rust_target: str) -> Dict[str, str]:
    env = os.environ.copy()
    if rust_target == "x86_64-unknown-linux-musl":
        env["CC_x86_64_unknown_linux_musl"] = "musl-gcc"
        env["CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER"] = "musl-gcc"
    elif rust_target == "aarch64-unknown-linux-musl":
        env["CC_aarch64_unknown_linux_musl"] = "aarch64-linux-musl-gcc"
        env["CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER"] = "aarch64-linux-musl-gcc"
    elif rust_target == "armv7-unknown-linux-musleabihf":
        env["CC_armv7_unknown_linux_musleabihf"] = "arm-linux-musleabihf-gcc"
        env["CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER"] = "arm-linux-musleabihf-gcc"
    return env


def _local_dep_config_args() -> List[str]:
    """Lines in $OCTOPILOT_CARGO_CONFIG, each passed as `cargo --config <line>`.

    Any application built with BRRTRouter and Octopilot can point it at a gitignored file of local overrides, e.g.
    sibling-checkout paths generated from [workspace.metadata.local-deps].
    CI leaves the variable unset.
    """
    path = os.environ.get("OCTOPILOT_CARGO_CONFIG", "").strip()
    if not path:
        return []
    file = Path(path)
    if not file.is_file():
        return []
    args: List[str] = []
    for line in file.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        args.extend(["--config", line])
    return args


def _run_build(
    project_root: Path,
    workspace_dir: str,
    rust_target: str,
    arch_name: str,
    use_zigbuild: bool,
    use_cross: bool,
    extra_args: List[str],
    package_name: Optional[str] = None,
) -> bool:
    """Run cargo/cross/zigbuild for workspace or a single package.

    When package_name is None, uses --workspace; otherwise uses -p package_name.
    Returns True on success.
    """
    workspace_path = project_root / workspace_dir
    manifest = workspace_path / "Cargo.toml"
    if not manifest.exists():
        print(f"❌ Cargo.toml not found in {workspace_path}", file=sys.stderr)
        return False

    package_args = ["--workspace"] if package_name is None else ["-p", package_name]
    # OCTOPILOT_CARGO_CONFIG names a gitignored file of `cargo --config` lines
    # (local dev overrides). Unset in CI, so CI keeps the git revs in Cargo.toml.
    config_args = _local_dep_config_args()

    if use_cross:
        cmd = [
            "cross",
            "build",
            "--manifest-path",
            str(manifest),
            "--target",
            rust_target,
        ] + package_args + extra_args
        try:
            subprocess.run(cmd, check=True, cwd=str(project_root))
            return True
        except subprocess.CalledProcessError as e:
            print(f"❌ Build failed for {arch_name}: {e}", file=sys.stderr)
            return False

    if use_zigbuild:
        cmd = [
            "cargo",
            *config_args,
            "zigbuild",
            "--manifest-path",
            str(manifest),
            "--target",
            rust_target,
        ] + package_args + extra_args
    else:
        cmd = [
            "cargo",
            *config_args,
            "build",
            "--manifest-path",
            str(manifest),
            "--target",
            rust_target,
        ] + package_args + extra_args
    try:
        env = _get_cargo_env(rust_target) if not use_zigbuild else os.environ.copy()
        subprocess.run(cmd, env=env, check=True, cwd=str(project_root))
        return True
    except subprocess.CalledProcessError as e:
        print(f"❌ Build failed for {arch_name}: {e}", file=sys.stderr)
        return False


def _build_for_arch(
    project_root: Path,
    target: str,
    rust_target: str,
    arch_name: str,
    use_zigbuild: bool,
    use_cross: bool,
    extra_args: List[str],
    workspace_dir: str = "microservices",
    package: Optional[str] = None,
) -> bool:
    print(f"🔨 Building for {arch_name} ({rust_target})...")
    # Before rustup: a project without a workspace manifest is reported as that on any machine,
    # whatever toolchain it has (or lacks).
    workspace_path = project_root / workspace_dir
    if not (workspace_path / "Cargo.toml").exists():
        print(f"❌ Cargo.toml not found in {workspace_path}", file=sys.stderr)
        return False
    if not use_cross and not _install_rust_target(rust_target):
        return False
    # jemalloc does not support armv7; disable default features on arm7.
    no_jemalloc = rust_target == "armv7-unknown-linux-musleabihf"
    build_extra = (["--no-default-features"] if no_jemalloc else []) + (extra_args or [])
    if target == "workspace":
        return _run_build(
            project_root, workspace_dir, rust_target, arch_name, use_zigbuild, use_cross, build_extra
        )

    parts = target.split("_", 1)
    if len(parts) < 2:
        print(
            "❌ Service name must be <system>_<module> (e.g., trader_amd or auth_idam)",
            file=sys.stderr,
        )
        return False
    _system, module = parts
    from brrtrouter_tooling.workspace.profile import load_profile

    crate_name = resolve_cargo_impl_package_name(
        package, module, prefix=load_profile(project_root).package_prefix
    )

    return _run_build(
        project_root,
        workspace_dir,
        rust_target,
        arch_name,
        use_zigbuild,
        use_cross,
        build_extra,
        package_name=crate_name,
    )


def _determine_architectures(requested: Optional[str]) -> List[str]:
    if requested == "all":
        return ["amd64", "arm64", "arm7"]
    if requested in ARCH_TARGETS:
        return [requested]
    if requested is None:
        return [detect_host_architecture()]
    raise ValueError(
        f"Unknown architecture: {requested}. Valid: amd64, arm64, arm7, all"
    )


def run(
    target: str,
    arch: Optional[str] = None,
    extra_args: Optional[List[str]] = None,
    project_root: Optional[Path] = None,
    workspace_dir: str = "microservices",
    package: Optional[str] = None,
) -> int:
    """Run host-aware build. Returns 0 on success, 1 on failure."""
    root = Path(project_root) if project_root is not None else Path.cwd()
    extra = extra_args or []
    try:
        archs = _determine_architectures(arch)

    except ValueError as e:
        print(f"❌ {e}", file=sys.stderr)
        return 1
    use_zigbuild = should_use_zigbuild()
    use_cross = should_use_cross()
    ok = True
    for a in archs:
        if not _build_for_arch(
            root,
            target,
            ARCH_TARGETS[a],
            a,
            use_zigbuild,
            use_cross,
            extra,
            workspace_dir=workspace_dir,
            package=package,
        ):
            ok = False
    if ok:
        print("🎉 All builds complete!")

        return 0
    print("❌ Some builds failed", file=sys.stderr)
    return 1
