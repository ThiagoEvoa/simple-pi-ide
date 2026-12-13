#!/usr/bin/env python3
"""Opt-in native close regression. Requires macOS GUI + Accessibility permission.

cargo build --locked --bin simple-pi-ide
python3 tests/native_spi014.py
python3 tests/native_spi014.py --actual-pi /opt/homebrew/bin/pi

Uses a controlled stalled executable by default. The optional actual Pi fixture
uses generated empty auth and an explicitly trusted disposable slow extension.
Never reads user Pi settings or targets processes not created by this script.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time


def wait_for(probe, description, timeout=10):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = probe()
        if value:
            return value
        time.sleep(0.05)
    raise AssertionError(f"Timed out: {description}")


def alive(pid):
    try:
        os.kill(pid, 0)  # zombies count as alive: disappearance requires reaping
        return True
    except ProcessLookupError:
        return False


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--actual-pi", type=Path)
    parser.add_argument("--app-binary", type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix="spi014-close-regression.") as temporary:
        root = Path(temporary)
        for directory in ["home", "agent", "bin", "project"]:
            (root / directory).mkdir()
        state = root / "home/Library/Application Support/simple-pi-ide"
        state.mkdir(parents=True)
        (state / "projects.json").write_text(json.dumps([
            {"name": "SPI014 close fixture", "path": str(root / "project")}
        ]))
        if args.actual_pi:
            (root / "bin/pi").symlink_to(args.actual_pi.resolve(strict=True))
            (root / "bin/node").symlink_to(Path(shutil.which("node")).resolve(strict=True))
            (root / "agent/settings.json").write_text(json.dumps({
                "defaultProvider": "openai", "defaultModel": "gpt-4o",
                "defaultProjectTrust": "ask",
            }))
            (root / "agent/auth.json").write_text("{}")
            (root / "agent/trust.json").write_text(json.dumps({str((root / "project").resolve()): True}))
            extensions = root / "project/.pi/extensions"
            extensions.mkdir(parents=True)
            (extensions / "slow-fixture.js").write_text(
                "import fs from 'node:fs'; export default async function(){ "
                "fs.writeFileSync('OWNED_CHILD_PID',String(process.pid)); "
                "await new Promise(resolve=>setTimeout(resolve,90000)); }")
        else:
            (root / "bin/pi").write_text(
                "#!/usr/bin/python3\nimport os,time\n"
                "with open('OWNED_CHILD_PID','w') as f: f.write(str(os.getpid()))\n"
                "time.sleep(90)\n")
            (root / "bin/pi").chmod(0o755)
        before = {p.name: p.read_bytes() for p in (root / "agent").iterdir()}
        driver = root / "native-driver"
        subprocess.run(["xcrun", "swiftc", str(repo / "tests/support/native_spi014.swift"),
                        "-o", str(driver)], check=True)
        env = {"HOME": str(root / "home"), "PATH": f"{root / 'bin'}:/usr/bin:/bin",
               "PI_CODING_AGENT_DIR": str(root / "agent")}
        child = None
        # An independently owned sentinel proves cleanup is not broad process killing.
        sentinel = subprocess.Popen(["/bin/sleep", "90"])
        with (root / "app.log").open("wb") as log:
            app = None
            def action(operation, argument=""):
                return subprocess.check_output([str(driver), str(app.pid), operation, argument], text=True)
            try:
                app = subprocess.Popen([str(args.app_binary or repo / "target/debug/simple-pi-ide")],
                                       env=env, stdout=log, stderr=log)
                wait_for(lambda: "SPI014 close fixture" in action("tree"), "owned window")
                for label in ["SPI014 close fixture", "New Chat in SPI014 close fixture", "Message composer"]:
                    action("click", label)
                subprocess.run(["osascript", "-e", 'tell application "System Events" to keystroke "SPI014 close draft"'],
                               check=True, capture_output=True)
                wait_for(lambda: "SPI014 close draft" in action("tree"), "editable draft")
                action("click", "Send")
                pid_file = root / "project/OWNED_CHILD_PID"
                child = int(wait_for(lambda: pid_file.read_text() if pid_file.exists() else None,
                                     "owned readiness child PID"))
                wait_for(lambda: "Checking Pi" in action("tree"), "pending readiness UI")
                assert alive(child), "Pi must still be pending at the instant of close"
                start = time.monotonic()
                action("close")  # native close button, not process termination
                # SPI-025: pending readiness belongs to the quit cohort. The
                # stalled startup must finish its bounded failure cleanup first;
                # failure keeps the app open and identifies its chat. Retry may
                # then quit because no run/child remains active.
                wait_for(lambda: "Stop Runs and Quit" in action("window-tree"), "readiness quit guard")
                action("click", "Stop Runs and Quit")
                wait_for(lambda: "Could not confirm stop" in action("window-tree"), "startup failure keeps app open", timeout=25)
                assert not alive(child), "failed readiness child must be reaped before retry"
                assert app.poll() is None, "failure must not exit the app"
                action("click", "Stop Runs and Quit")
                app.wait(timeout=5)
                assert not alive(child), "Pi must be terminated AND reaped before normal app exit"
                print(f"Owned Pi {child} absent after native close, app exit {app.returncode}", flush=True)
                assert app.returncode == 0, f"unexpected app exit {app.returncode}"
                assert sentinel.poll() is None, "unrelated process must remain running"
                assert all((root / "agent" / name).read_bytes() == value for name, value in before.items())
                assert (root / "agent/trust.json").exists() == ("trust.json" in before)
                assert not (root / "agent/sessions").exists()
                print(f"PASS readiness lifetime after native close: app exit {app.returncode}; "
                      f"owned Pi {child} absent (reaped); sentinel alive; "
                      f"auth/trust/session unchanged; {time.monotonic() - start:.2f}s", flush=True)
            except Exception:
                log.flush()
                print((root / "app.log").read_text())
                raise
            finally:
                if app is not None and app.poll() is None:
                    # Prefer the same normal shutdown path if an assertion fails.
                    try:
                        action("close")
                        app.wait(timeout=5)
                    except (subprocess.SubprocessError, OSError):
                        app.kill()
                        app.wait(timeout=5)
                if child and alive(child):
                    os.kill(child, 9)  # failure cleanup: only our disposable fixture's PID
                sentinel.terminate()
                sentinel.wait(timeout=5)


if __name__ == "__main__":
    main()
