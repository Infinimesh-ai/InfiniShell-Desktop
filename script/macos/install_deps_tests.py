#!/usr/bin/env python3
"""使用命令替身验证依赖安装入口，不调用真实包管理器或网络。"""

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest


REPO = Path(__file__).resolve().parents[2]
SCRIPTS = (
    "script/install_cargo_build_deps",
    "script/install_cargo_test_deps",
    "script/install_cargo_release_deps",
    "script/macos/install_build_deps",
    "script/macos/install_test_deps",
    "script/macos/bootstrap",
)
MOCK = """import json
import os
from pathlib import Path
import sys

name = Path(sys.argv[0]).name
call = {"name": name, "args": sys.argv[1:],
        "no_update": os.environ.get("HOMEBREW_NO_AUTO_UPDATE"),
        "developer_dir": os.environ.get("DEVELOPER_DIR")}
with open(os.environ["INSTALL_LOG"], "a") as log:
    log.write(json.dumps(call) + "\\n")
if os.environ.get("FAIL_COMMAND") == " ".join([name, *sys.argv[1:]]):
    sys.exit(19)
if name == "uname":
    print("Darwin")
elif name == "xcode-select":
    print(os.environ["DEVELOPER_DIR"])
"""


class InstallDependenciesTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="macos-deps-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.log = self.root / "calls.jsonl"
        self.bin = self.root / "bin"
        self.bin.mkdir()
        for relative in SCRIPTS:
            source = REPO / relative
            target = self.root / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, target)
        for name in ("brew", "cargo", "uname", "xcodebuild", "xcode-select",
                     "pwsh", "rustup", "docker", "gcloud"):
            self.write_mock(self.bin / name)
        for name in ("install_cargo_binstall", "install_channel_config", "install_cargo_bundle"):
            self.write_mock(self.root / "script" / name)
        (self.root / "script/warp_sudo").write_text('warp_sudo() { "$@"; }\n')
        self.developer_dir = self.root / "Xcode.app/Contents/Developer"
        tool = self.developer_dir / "usr/bin/xcodebuild"
        tool.parent.mkdir(parents=True)
        self.write_mock(tool)

    def write_mock(self, path):
        path.write_text(f"#!{sys.executable}\n{MOCK}")
        path.chmod(0o755)

    def run_script(self, script, *args, ci=True, fail=None, expected=0):
        env = {
            "PATH": f"{self.bin}:/usr/bin:/bin",
            "GITHUB_ACTIONS": "true" if ci else "false",
            "INSTALL_LOG": str(self.log),
            "DEVELOPER_DIR": str(self.developer_dir),
            "WARP_SKIP_GCLOUD_AUTH": "1",
        }
        if "TMPDIR" in os.environ:
            env["TMPDIR"] = os.environ["TMPDIR"]
        if fail is not None:
            env["FAIL_COMMAND"] = fail
        result = subprocess.run(
            ["/bin/bash", script, *args], cwd=self.root, env=env,
            capture_output=True, text=True, timeout=15,
        )
        self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
        return [json.loads(line) for line in self.log.read_text().splitlines()]

    def run_action(self, *, test=False, release=False, **kwargs):
        action = (REPO / ".github/actions/prepare_environment/action.yml").read_text()
        block = action.split("    - name: Install dependencies\n", 1)[1]
        block = block.split("    - name: Install Node\n", 1)[0]
        block = block.split("      run: |\n", 1)[1]
        source = "\n".join(line[8:] for line in block.splitlines() if line.strip())

        def resolve(match):
            expression = match.group(1).strip()
            if expression == "steps.repo-root.outputs.path":
                return str(self.root)
            values = {
                "inputs.target_os == 'macos'": True,
                "inputs.target_os == 'linux'": False,
                "inputs.target_os == 'windows'": False,
                "inputs.target_os == 'wasm'": False,
                "inputs.install_test_deps == 'true'": test,
                "inputs.install_release_deps == 'true'": release,
                "inputs.target_os": "macos",
            }
            value = values[expression]
            return str(value).lower()

        source = re.sub(r"\$\{\{(.*?)\}\}", resolve, source)
        entry = self.root / "action.sh"
        # GitHub 的 bash 执行器默认开启失败即退出。
        entry.write_text("set -e\n" + source + "\n")
        return self.run_script(str(entry), **kwargs)

    def assert_platform_install_once(self, calls):
        for tool in ("install_cargo_binstall", "install_channel_config"):
            self.assertEqual(sum(call["name"] == tool for call in calls), 1)
        brew = [call for call in calls if call["name"] == "brew"]
        self.assertEqual(sum(call["args"] == ["install", "protobuf"] for call in brew), 1)
        self.assertTrue(all(call["no_update"] == "1" for call in brew))
        self.assertTrue(all(call["args"][0] != "update" for call in brew))
        metal = [call for call in calls if call["name"] == "xcodebuild"]
        self.assertEqual(len(metal), 1)
        self.assertEqual(metal[0]["args"], ["-downloadComponent", "MetalToolchain"])
        self.assertEqual(metal[0]["developer_dir"], str(self.developer_dir))

    def test_action_routes_preserve_test_and_release_dependencies(self):
        for test, release in ((False, False), (True, False), (False, True), (True, True)):
            with self.subTest(test=test, release=release):
                self.log.unlink(missing_ok=True)
                calls = self.run_action(test=test, release=release)
                self.assert_platform_install_once(calls)
                shells = [call for call in calls if call["args"] == ["install", "fish", "bash", "vim"]]
                self.assertEqual(len(shells), int(test))
                about = [call for call in calls if "cargo-about" in call["args"]]
                self.assertEqual(len(about), int(release))
                if release:
                    self.assertEqual(about[0]["args"], ["install", "--locked", "--version", "0.9.1", "--features", "cli", "cargo-about"])

    def test_nested_install_failures_reach_all_entrypoints(self):
        for entry in SCRIPTS[:3] + ("script/macos/install_test_deps", "script/macos/bootstrap"):
            for failure in ("install_cargo_binstall", "xcodebuild -downloadComponent MetalToolchain", "brew install protobuf"):
                with self.subTest(entry=entry, failure=failure):
                    self.log.unlink(missing_ok=True)
                    calls = self.run_script(entry, fail=failure, expected=19)
                    last = calls[-1]
                    self.assertEqual(" ".join([last["name"], *last["args"]]), failure)

    def test_action_stops_when_brew_install_fails(self):
        calls = self.run_action(test=True, release=True, fail="brew install fish bash vim", expected=19)
        self.assertFalse(any("cargo-about" in call["args"] for call in calls))

    def test_private_channel_config_remains_optional(self):
        calls = self.run_script("script/install_cargo_build_deps", fail="install_channel_config")
        self.assert_platform_install_once(calls)

    def test_developer_build_keeps_diesel_install(self):
        calls = self.run_script("script/install_cargo_build_deps", ci=False)
        self.assert_platform_install_once(calls)
        self.assertTrue(any(call["args"] == ["binstall", "--force", "-y", "diesel_cli"] for call in calls))

    def test_bootstrap_refreshes_only_outside_ci(self):
        for ci in (False, True):
            with self.subTest(ci=ci):
                self.log.unlink(missing_ok=True)
                calls = self.run_script("script/macos/bootstrap", ci=ci)
                updates = [call for call in calls if call["name"] == "brew" and call["args"] == ["update"]]
                self.assertEqual(len(updates), int(not ci))
                if ci:
                    self.assertTrue(all(call["no_update"] == "1" for call in calls if call["name"] == "brew"))
                self.assertEqual(sum(call["args"] == ["install", "protobuf"] for call in calls), 1)


if __name__ == "__main__":
    unittest.main()
