"""Real macOS packaging smoke test; run: python3 -m unittest discover -s tests -p test_macos_package.py -v."""
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts/package-macos.sh"


@unittest.skipUnless(sys.platform == "darwin", "Requires macOS signing and disk-image tools")
class MacOSPackageTest(unittest.TestCase):
    def test_download_contains_launchable_bundle_and_install_shortcut(self):
        with tempfile.TemporaryDirectory(prefix="pi package test ") as tmp:
            root = Path(tmp)
            source = root / "fixture.c"
            source.write_text('''#include <stdio.h>
#include <stdlib.h>
int main(int argc, char **argv) {
    const char *value = getenv("SPI_PACKAGE_TEST");
    puts(value ? value : "missing login environment");
    for (int i = 1; i < argc; i++) puts(argv[i]);
    return 0;
}
''')
            binary = root / "fixture"
            subprocess.run(["cc", str(source), "-o", str(binary)], check=True)
            output = root / "release files"
            subprocess.run(["bash", str(SCRIPT), str(binary), str(output), "42", "0.0.1"], check=True)
            app = output / "Simple Pi IDE.app"
            with (app / "Contents/Info.plist").open("rb") as handle:
                info = plistlib.load(handle)
            self.assertEqual(info["CFBundleVersion"], "42")
            self.assertEqual(info["CFBundleShortVersionString"], "0.0.1")
            self.assertEqual(info["LSMinimumSystemVersion"], "12.0")
            self.assertEqual(info["CFBundleIconFile"], "AppIcon")
            self.assertTrue((app / "Contents/Resources/AppIcon.icns").is_file())
            zdotdir = root / "login config"
            zdotdir.mkdir()
            (zdotdir / ".zprofile").write_text("export SPI_PACKAGE_TEST=login-loaded\n")
            env = dict(os.environ, ZDOTDIR=str(zdotdir))
            result = subprocess.run(
                [str(app / "Contents/MacOS" / info["CFBundleExecutable"]), "argument with spaces", "*.txt"],
                env=env, text=True, capture_output=True, check=True,
            )
            self.assertEqual(result.stdout.splitlines(), ["login-loaded", "argument with spaces", "*.txt"])
            subprocess.run(["shasum", "-a", "256", "-c", "SHA256SUMS.txt"], cwd=output, check=True)
            mount = root / "mounted image"
            mount.mkdir()
            subprocess.run(["hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", str(mount),
                            str(output / "Simple-Pi-IDE-apple-silicon.dmg")], check=True)
            try:
                self.assertEqual(os.readlink(mount / "Applications"), "/Applications")
                self.assertTrue((mount / "READ ME.txt").is_file())
                subprocess.run(["codesign", "--verify", "--deep", "--strict",
                                str(mount / "Simple Pi IDE.app")], check=True)
            finally:
                subprocess.run(["hdiutil", "detach", str(mount)], check=True)
            # Refuse destructive reuse of an existing output bundle.
            result = subprocess.run(["bash", str(SCRIPT), str(binary), str(output), "42", "0.0.1"],
                                    text=True, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("Already exists", result.stderr)
            self.assertTrue((app / "Contents/MacOS/simple-pi-ide-bin").is_file())

    def test_invalid_inputs_do_not_create_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "output"
            for binary, build, version in [("/nonexistent/pi", "1", "0.0.1"),
                                            ("/usr/bin/true", "bad", "0.0.1"),
                                            ("/usr/bin/true", "1", "<invalid>")]:
                with self.subTest(binary=binary, build=build, version=version):
                    result = subprocess.run(["bash", str(SCRIPT), binary, str(output), build, version],
                                            text=True, capture_output=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
