"""Host-aware builds check the workspace manifest before they touch rustup.

Both build modules (``brrtrouter_tooling.build.host_aware`` and
``brrtrouter_tooling.workspace.build.host_aware``) used to run ``rustup target list --installed``
first. On a machine where that fails (no rustup, or the toolchain pinned by ``rust-toolchain.toml``
not installed) a project with no ``Cargo.toml`` was reported as a rustup error. These tests pin
the order and, separately, what a rustup failure looks like when the manifest is there.
"""

import subprocess

import pytest

from brrtrouter_tooling.build import host_aware as generic
from brrtrouter_tooling.workspace.build import host_aware as workspace

MODULES = [pytest.param(generic, id="build"), pytest.param(workspace, id="workspace.build")]


def _native_build(monkeypatch, module):
    """Neither cross nor zigbuild: the path that asks rustup for the target."""
    monkeypatch.setattr(module, "should_use_cross", lambda: False)
    monkeypatch.setattr(module, "should_use_zigbuild", lambda: False)


def _manifest_dir(module, tmp_path):
    """Where `module` looks for the workspace manifest of the project at `tmp_path`."""
    if module is workspace:
        return workspace._workspace_path(tmp_path)
    return tmp_path / "microservices"


@pytest.mark.parametrize("module", MODULES)
def test_missing_manifest_is_reported_without_running_anything(
    module, tmp_path, monkeypatch, capsys
):
    _native_build(monkeypatch, module)

    def no_subprocess(*args, **kwargs):
        msg = f"no command may run before the manifest check: {args!r}"
        raise AssertionError(msg)

    monkeypatch.setattr(module.subprocess, "run", no_subprocess)

    code = module.run("workspace", "amd64", project_root=tmp_path)

    captured = capsys.readouterr()
    assert code == 1
    assert "Cargo.toml not found" in captured.err
    assert "rustup" not in captured.out + captured.err


@pytest.mark.parametrize("module", MODULES)
def test_missing_manifest_is_reported_for_a_service_target_too(
    module, tmp_path, monkeypatch, capsys
):
    _native_build(monkeypatch, module)
    monkeypatch.setattr(
        module,
        "_install_rust_target",
        lambda target: pytest.fail("rustup consulted before the manifest check"),
    )

    code = module.run("acme_budget", "amd64", project_root=tmp_path)

    assert code == 1
    assert "Cargo.toml not found" in capsys.readouterr().err


@pytest.mark.parametrize("module", MODULES)
def test_rustup_failure_fails_the_build_and_says_why(module, tmp_path, monkeypatch, capsys):
    """With the manifest present, a failing rustup is reported as itself and nothing is built."""
    _native_build(monkeypatch, module)
    manifest_dir = _manifest_dir(module, tmp_path)
    manifest_dir.mkdir(parents=True, exist_ok=True)
    (manifest_dir / "Cargo.toml").write_text("[workspace]\nmembers = []\n")
    commands = []

    def rustup_fails(cmd, *args, **kwargs):
        commands.append(list(cmd))
        if cmd[0] == "rustup":
            raise subprocess.CalledProcessError(1, cmd)
        msg = f"nothing may be built after rustup failed: {cmd!r}"
        raise AssertionError(msg)

    monkeypatch.setattr(module.subprocess, "run", rustup_fails)

    code = module.run("workspace", "amd64", project_root=tmp_path)

    captured = capsys.readouterr()
    assert code == 1
    assert commands == [["rustup", "target", "list", "--installed"]]
    assert "rustup" in captured.err
    assert "Cargo.toml not found" not in captured.err


@pytest.mark.parametrize("module", MODULES)
def test_rustup_not_installed_fails_the_build(module, tmp_path, monkeypatch, capsys):
    _native_build(monkeypatch, module)
    manifest_dir = _manifest_dir(module, tmp_path)
    manifest_dir.mkdir(parents=True, exist_ok=True)
    (manifest_dir / "Cargo.toml").write_text("[workspace]\nmembers = []\n")

    def no_rustup(cmd, *args, **kwargs):
        raise FileNotFoundError(2, "No such file or directory", cmd[0])

    monkeypatch.setattr(module.subprocess, "run", no_rustup)

    code = module.run("workspace", "amd64", project_root=tmp_path)

    assert code == 1
    assert "Cargo.toml not found" not in capsys.readouterr().err
