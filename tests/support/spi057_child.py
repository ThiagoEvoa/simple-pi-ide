#!/usr/bin/python3
"""Disposable child: signal EOF, then wait for a controlled release, or hang.

No subprocesses, provider access, credentials, or personal state.
"""
import pathlib
import sys
import time

root = pathlib.Path(sys.argv[1])
mode = sys.argv[2]
(root / "started").touch()
if mode == "exited":
    sys.exit(0)
sys.stdin.read()
(root / "eof").touch()
if mode == "normal":
    sys.exit(0)
while mode == "forced" or not (root / "release").exists():
    time.sleep(0.002)
