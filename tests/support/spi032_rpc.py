#!/usr/bin/python3
"""Disposable Pi boundary for SPI-032 missing-folder history scenarios.

Records every launch into `spi032-pi-launches` so the behavior test can
prove that no Pi process — and therefore no prompt — is ever reached when a
saved working folder is missing. The script never answers any RPC: a launch
leaves the externally observable evidence the test asserts on.
"""
import json
import os
import sys
from pathlib import Path

root = Path(os.environ['PI_CODING_AGENT_DIR']).parent
with (root / 'spi032-pi-launches').open('a') as log:
    log.write(json.dumps(sys.argv[1:]) + '\n')
sys.exit(1)