"""External assertions shared by native fixtures after SPI-029 persistence.

Scripted executables report allocated identities but need not emulate Pi's
JSONL writer. Actual-Pi tests require saved histories, all with app-owned bindings.
"""
import json
from pathlib import Path


def assert_bound_sessions(state, agent, *, actual_pi):
    bindings = [json.loads(p.read_text()) for p in (state / 'session-associations').glob('*.json')]
    assert bindings, 'a successful Send must bind its Pi identity'
    sessions = list((agent / 'sessions').glob('**/*.jsonl'))
    if actual_pi:
        assert sessions, 'actual Pi must save sent conversations'
    for path in sessions:
        header = json.loads(path.read_bytes().splitlines()[0])
        matches = [r for r in bindings if r['session_id'] == header['id']]
        assert len(matches) == 1, (header, bindings)
        record = matches[0]
        assert Path(record['session_file']) == path
        assert record['effective_cwd'] == header['cwd']
        assert Path(record['project_path']).is_absolute()
