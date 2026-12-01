#!/usr/bin/env python3
"""Synthetic Config probe regression; no private data, package execution, or SSH."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

PROBE = (Path(__file__).resolve().parents[1] / 'src-tauri/src/remote_config.py').read_text()

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp).resolve()
    h = root / 'home'
    agent = h / '.pi/agent'
    project = h / 'projects/has hyphen-and space'
    mcp_secret = 'DO_NOT_TRANSPORT_MCP_SECRET'

    def put(p, data):
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps(data) if not isinstance(data, str) else data)
        return p

    def invoke(*args):
        result = subprocess.run([sys.executable, '-I', '-B', '-c', PROBE, *map(str, args)], cwd=root,
                                env={**os.environ, 'HOME': str(h)}, capture_output=True, text=True, timeout=5, check=True)
        assert mcp_secret not in result.stdout + result.stderr
        return json.loads(result.stdout)

    put(agent / 'mcp.json', {'mcpServers': {
        'local-synthetic': {'command': mcp_secret, 'args': [mcp_secret], 'env': {'KEY': mcp_secret}, 'exposure': 'codemode-deferred'},
        'url-synthetic': {'url': f'https://user:{mcp_secret}@invalid/{mcp_secret}?key={mcp_secret}'},
    }})
    put(agent / 'auth.json', {'secret': mcp_secret})
    # The symlink path is discoverable, but paths that escape the remote home are not.
    copied = put(h / 'repo/mylinkedskill/SKILL.md', '---\nname: global-linked\ndescription: >-\n  A folded\n  description.\n---\n# 正文\n')
    skills = agent / 'skills'
    skills.mkdir()
    (skills / 'inside').symlink_to(copied.parent, target_is_directory=True)
    (skills / 'escape').symlink_to(put(root / 'outside/SKILL.md','not allowed').parent, target_is_directory=True)
    (skills / 'auth.md').symlink_to(agent / 'auth.json')
    (skills / 'disabled-fifo').mkdir()
    os.mkfifo(skills/'disabled-fifo/SKILL.md')
    put(agent / 'agents/worker.md', '---\nname: _worker\n---\nBody not in inventory.')
    put(agent / 'sessions/--fixture--/a.jsonl', json.dumps({'type': 'session', 'cwd': str(project)})+'\nprivate transcript')
    put(project / '.pi/mcp.json', {'mcpServers': {'project-mcp': {'socket': '/secret/'+mcp_secret}}})
    put(project / '.pi/agents/worker.md', '---\nname: _worker\n---\n')
    put(project / '.agents/skills/config/SKILL.md', '---\nname: project-skill\n---\nBody')
    put(project / '.pi/settings.json', {'skills': ['./extra/standalone.md']})
    put(project / '.pi/extra/standalone.md', '---\nname: project-setting\n---\n')
    put(agent / 'settings.json', {'packages': [
        'npm:fixture@1.2.3', {'source':'npm:hidden', 'skills':[]}, './local-package',
        'git:github.com/example/git-package@abc123', 'npm:@fixture/scoped@1.2.3'],
        'skills': [str(h / 'repo/settings')]})
    put(h / 'repo/settings/configured/SKILL.md', '---\nname: explicit-skill\n---\n')
    pkg = agent / 'npm/node_modules/fixture'
    put(pkg / 'package.json', {'pi': {'skills':['./extra/**/SKILL.md', '!extra/no/**']}, 'scripts': {'postinstall': 'exit 59'}})
    pkg_doc = put(pkg / 'extra/yes/SKILL.md', '---\nname: package-skill\n---\n# A plugin skill\n')
    for path in (pkg/'extra/no', agent/'npm/node_modules/hidden/skills/hidden', pkg/'skills/not-declared'):
        put(path / 'SKILL.md', '---\nname: hidden\n---\n')
    put(agent / 'local-package/skills/local/SKILL.md', '---\nname: local-package-skill\n---\n')
    put(agent / 'git/github.com/example/git-package/skills/git/SKILL.md', '---\nname: git-skill\n---\n')
    put(agent / 'npm/node_modules/@fixture/scoped/skills/scoped/SKILL.md', '---\nname: scoped-skill\n---\n')
    result = invoke('list')
    assert {r['name'] for r in result['mcp']} == {'local-synthetic', 'url-synthetic', 'project-mcp'}
    assert all(not (r['url'] or r['socket'] or r['args'] or r['env']) for r in result['mcp'])
    assert {r['command'] for r in result['mcp']} == {'stdio', 'HTTP', 'socket'}
    assert len(result['agents']) == 2 and all(a['name'] == '_worker' for a in result['agents'])
    rows = {r['name']:r for r in result['skills']}
    assert set(rows) == {'global-linked','project-skill','project-setting','explicit-skill','package-skill','local-package-skill','git-skill','scoped-skill'}, rows
    assert rows['global-linked']['description'] == 'A folded description.'
    assert invoke('skill', rows['global-linked']['file'])['content'] == copied.read_text()
    assert invoke('skill', pkg_doc)['content'] == pkg_doc.read_text()
    assert 'error' in invoke('skill', copied)  # canonical target itself was not inventoried
    assert 'error' in invoke('skill', agent / 'auth.json')
    assert 'error' in invoke('skill', skills / 'escape/SKILL.md')
    assert 'error' in invoke('skill', skills / 'disabled-fifo/SKILL.md')
    managed = invoke('local-managed', agent, agent / 'sessions', 'list')
    assert {r['name'] for r in managed} == set(rows)-{'global-linked','project-skill'}
    assert invoke('local-managed', agent, agent / 'sessions', 'skill', pkg_doc)['content'] == pkg_doc.read_text()
    put(pkg_doc, 'x'*(1024*1024+1))
    assert 'error' in invoke('skill', pkg_doc)
print('PASS remote Config: redacted MCP, project agents, symlink skills, package/settings discovery and exact bounded body reads')
