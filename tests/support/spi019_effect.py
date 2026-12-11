# Executed only in the controlled Pi subprocess / actual Pi's bash tool.
# The provider does not perform these filesystem effects itself.
import json
import os
from pathlib import Path
import time

root = Path(EVIDENCE_ROOT)
receipt = {'pid': os.getpid(), 'cwd': os.getcwd(), 'label': LABEL,
           'marker': Path('MARKER.txt').read_text()}
(root / ('active-' + LABEL + '.json')).write_text(json.dumps(receipt))
deadline = time.monotonic() + 180
while not (root / ('release-' + LABEL)).exists():
    if time.monotonic() >= deadline:
        raise RuntimeError('fixture barrier timed out')
    time.sleep(0.01)
Path('.spi019-' + LABEL + '.txt').write_text(LABEL)
(root / ('finished-' + LABEL + '.json')).write_text(json.dumps(receipt))
print('SPI019 completed ' + LABEL + ' cwd=' + os.getcwd() + ' marker=' + receipt['marker'])
