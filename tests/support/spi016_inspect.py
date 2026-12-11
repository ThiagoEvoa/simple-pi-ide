import json, os, subprocess
from pathlib import Path
if mutate:
    Path('committed.txt').write_text('chat A edit')
snapshot = {'cwd': os.getcwd(), 'head': subprocess.check_output(['/usr/bin/git', 'rev-parse', 'HEAD'], text=True).strip()}
for name in ['committed.txt', 'staged-tracked.txt', 'removed.txt', 'staged-only.txt', 'untracked-only.txt', 'ignored-only.txt']:
    path = Path(name)
    snapshot[name] = path.read_text() if path.exists() else None
print('SPI016 snapshot: ' + json.dumps(snapshot, sort_keys=True))
