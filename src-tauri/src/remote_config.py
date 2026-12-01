"""Read-only Config inventory. Run via SSH without importing or running Pi packages."""
import fnmatch
import json
import os
from pathlib import Path
import re
import stat
import sys
from urllib.parse import urlsplit

HOME = Path.home().resolve()
AGENT = HOME / '.pi/agent'
SESSIONS = AGENT / 'sessions'
META = 64 * 1024
DOC = 1024 * 1024
MAX_ROWS = 512


def allowed(path):
    try:
        real = path.resolve(strict=True)
        return real if real != HOME and HOME in real.parents else None
    except (OSError, RuntimeError, ValueError):
        return None


def read(path, limit, suffix=None, prefix=False, first_line=False):
    real = allowed(path)
    if real is None or (suffix is not None and real.suffix != suffix):
        return None
    fd = None
    try:
        # Follow intentionally configured symlinks only while resolving them;
        # reopen the resolved path without following replacements or FIFOs.
        fd = os.open(HOME, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        parts = real.relative_to(HOME).parts
        for part in parts[:-1]:
            child = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
            os.close(fd)
            fd = child
        child = os.open(parts[-1], os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW, dir_fd=fd)
        with os.fdopen(child, 'rb') as f:
            if not stat.S_ISREG(os.fstat(f.fileno()).st_mode):
                return None
            data = f.readline(limit + 1) if first_line else f.read(limit if prefix else limit + 1)
        if len(data) <= limit:
            return data.decode('utf-8-sig' if prefix else 'utf-8', errors='ignore' if prefix else 'strict')
    except (OSError, ValueError):
        return None
    finally:
        if fd is not None:
            os.close(fd)


def json_file(path):
    try:
        data = json.loads(read(path, DOC, '.json') or '{}')
        return data if isinstance(data, dict) else {}
    except (ValueError, RecursionError):
        return {}


def children(path, limit=MAX_ROWS):
    real = allowed(path)
    if real is None or not real.is_dir():
        return []
    try:
        with os.scandir(real) as entries:
            # Keep the logical path for display/lookup (including an explicit alias).
            return [path / entry.name for entry in sorted_limited(entries, limit)]
    except OSError:
        return []


def sorted_limited(entries, limit):
    from itertools import islice
    return sorted(islice(entries, limit), key=lambda e: e.name)


def projects():
    found = set()
    for directory in children(SESSIONS, 256):
        if not directory.name.startswith('--'):
            continue
        # Take a bounded sample of history headers, not transcript bodies.
        for file in children(directory, 12):
            if file.suffix != '.jsonl':
                continue
            try:
                line = read(file, META, '.jsonl', first_line=True) or ''
                row = json.loads(line)
                p = Path(row['cwd'])
                if row.get('type') == 'session' and p.is_absolute() and p == allowed(p) and p.is_dir():
                    found.add(p)
                    break
            except (ValueError, KeyError, TypeError, AttributeError, RecursionError):
                continue
    return sorted(found)


def frontmatter(path):
    text = read(path, META, '.md', prefix=True)
    if text is None:
        return None
    lines = text.splitlines()
    if not lines or lines[0].strip() != '---':
        return {}
    result = {}
    for i, line in enumerate(lines[1:], 1):
        if line.strip() == '---':
            break
        match = re.match(r'^(name|description|tools):\s*(.*)$', line)
        if match:
            value = match[2].strip().strip('"\'')
            if match[1] == 'description' and value in ('>', '>-', '|', '|-'):
                parts = []
                for current in lines[i + 1:]:
                    if current and not current[0].isspace():
                        break
                    parts.append(current.strip())
                value = (' ' if value.startswith('>') else '\n').join(parts).strip()
            result[match[1]] = value[:2048]
    return result


def mcp_rows(path, source):
    doc = json_file(path)
    entries = doc.get('mcpServers', doc)
    if not isinstance(entries, dict):
        return
    for name, conf in list(entries.items())[:MAX_ROWS]:
        if not isinstance(conf, dict):
            continue
        transport = next((t for t in ('command', 'url', 'socket') if isinstance(conf.get(t), str)), None)
        if not transport:
            continue
        def flag(key):
            return conf[key] if isinstance(conf.get(key), bool) else None
        # Do not ship endpoints, commands, arguments, headers, or env values.
        # Even URL paths or CLI arguments can carry credentials.
        exposure = conf.get('exposure')
        yield dict(name=name[:256], command={'command':'stdio', 'url':'HTTP', 'socket':'socket'}[transport],
                   args=[], env=[], enabled=flag('enabled'), disabled=flag('disabled'),
                   socket=None, url=None, source=source, configPath=str(path),
                   dialect='adapter' if path.name == '.mcp.json' or any(k in conf for k in ('disabled', 'socket', 'directTools')) else 'shared',
                   exposure=exposure if exposure in ('direct', 'hidden', 'codemode', 'codemode-deferred') else None,
                   toolExposure={}, directTools=None)


def path_ref(value, base):
    if not isinstance(value, str) or not value or '\x00' in value:
        return None
    if value.startswith('~/'):
        return HOME / value[2:]
    p = Path(value)
    return p if p.is_absolute() else base / p


def package_path(source, base):
    if source.startswith('npm:'):
        match = re.fullmatch(r'npm:((?:@[\w.-]+/)?[\w.-]+)(?:@[^/]+)?', source)
        if match:
            name = match[1]
            if all(part not in ('.', '..') for part in name.split('/')):
                return base / 'npm/node_modules' / name, name
        return None, ''
    if source.startswith(('git:', 'https://', 'http://')):
        value = source.removeprefix('git:')
        try:
            parsed = urlsplit(value if '://' in value else 'https://' + value)
            bits = parsed.path.strip('/').split('/')
            bits[-1] = bits[-1].split('@', 1)[0].removesuffix('.git')
            if not parsed.hostname or parsed.query or parsed.fragment or not all(re.fullmatch(r'[\w-][\w.-]*', x) for x in [parsed.hostname, *bits]):
                return None, ''
            return base / 'git' / parsed.hostname / Path(*bits), bits[-1]
        except ValueError:
            return None, ''
    p = path_ref(source, base)
    return p, p.name if p else ''


def skill_tree(root, depth=0, seen=None):
    if depth > 6 or root.name in ('node_modules', '.git'):
        return
    real = allowed(root)
    if real is None:
        return
    if real.is_file():
        if root.suffix == '.md' and real.suffix == '.md':
            yield root
        return
    if seen is None:
        seen = set()
    if real in seen or len(seen) >= MAX_ROWS:
        return
    seen.add(real)
    for p in children(root):
        # Pi-style directories expose SKILL.md; standalone Markdown is
        # supported at a root. Support files don't become selectable skills.
        if p.name.startswith('.'):
            continue
        real_child = allowed(p)
        if real_child is None:
            continue
        if real_child.is_dir():
            yield from skill_tree(p, depth + 1, seen)
        elif p.name == 'SKILL.md' or (depth == 0 and p.suffix == '.md'):
            if real_child.suffix == '.md':
                yield p


def matches(rel, pattern):
    pattern = pattern.removeprefix('./')
    return (fnmatch.fnmatchcase(rel, pattern) or rel.startswith(pattern.rstrip('/') + '/')
            or ('**/' in pattern and matches(rel, pattern.replace('**/', '', 1))))


def package_skills(package, manifest):
    if not isinstance(manifest, list):
        yield from skill_tree(package / 'skills')
        return
    seen = set()
    for pattern in manifest[:MAX_ROWS]:
        if not isinstance(pattern, str) or not pattern or pattern.startswith(('!', '-')):
            continue
        pattern = pattern.lstrip('+').removeprefix('./')
        if not pattern or Path(pattern).is_absolute() or '..' in Path(pattern).parts:
            continue
        prefix = re.split(r'[*?\[]', pattern, maxsplit=1)[0]
        probe = package / (prefix.rsplit('/', 1)[0] if prefix and '/' in prefix else '.') if prefix != pattern else package / pattern
        for doc in skill_tree(probe):
            rel = doc.relative_to(package).as_posix()
            if doc in seen or not matches(rel, pattern) or any(isinstance(n, str) and n.startswith(('!', '-')) and matches(rel, n[1:]) for n in manifest):
                continue
            seen.add(doc)
            yield doc


def settings_skills(config, base):
    roots = config.get('skills', [])
    if isinstance(roots, list):
        for ref in roots[:MAX_ROWS]:
            path = path_ref(ref, base)
            if path is not None:
                for doc in skill_tree(path):
                    yield doc, 'settings'
    packages = config.get('packages', [])
    if not isinstance(packages, list):
        return
    for entry in packages[:MAX_ROWS]:
        source = entry.get('source') if isinstance(entry, dict) else entry
        if not isinstance(source, str):
            continue
        package, name = package_path(source, base)
        if package is None or allowed(package) is None or not package.is_dir():
            continue
        meta = json_file(package / 'package.json').get('pi', {})
        manifest = meta.get('skills') if isinstance(meta, dict) else None
        filters = entry.get('skills') if isinstance(entry, dict) else None
        for doc in package_skills(package, manifest):
            rel = doc.relative_to(package).as_posix()
            if isinstance(filters, list):
                pos = [x.lstrip('+') for x in filters if isinstance(x, str) and not x.startswith(('!', '-'))]
                neg = [x[1:] for x in filters if isinstance(x, str) and x.startswith(('!', '-'))]
                if not filters or (pos and not any(matches(rel, x) for x in pos)) or any(matches(rel, x) for x in neg):
                    continue
            yield doc, 'package: ' + name


def skill_paths(cwds, managed_only=False):
    if not managed_only:
        yield from ((p, 'global') for p in skill_tree(AGENT / 'skills'))
    yield from settings_skills(json_file(AGENT / 'settings.json'), AGENT)
    for cwd in cwds:
        if not managed_only:
            for kind in ('.agents/skills', '.pi/skills'):
                yield from ((p, str(cwd)) for p in skill_tree(cwd / kind))
        yield from settings_skills(json_file(cwd / '.pi/settings.json'), cwd / '.pi')


def skill_index(cwds, managed_only=False):
    out = {}
    for p, source in skill_paths(cwds, managed_only):
        file = str(Path(os.path.abspath(p)))
        if file not in out and allowed(Path(file)) is not None:
            fm = frontmatter(Path(file))
            if fm is not None:
                out[file] = dict(file=file, source=source, name=fm.get('name', p.parent.name if p.name == 'SKILL.md' else p.stem), description=fm.get('description', ''))
                if len(out) >= MAX_ROWS:
                    break
    return out


def main():
    global AGENT, SESSIONS
    args = sys.argv[1:]
    managed_only = args[:1] == ['local-managed']
    if managed_only:
        AGENT, SESSIONS = map(Path, args[1:3])
        args = args[3:]
    cwds = projects()
    skills = skill_index(cwds, managed_only)
    if len(args) == 2 and args[0] == 'skill':
        key = args[1]
        text = read(Path(key), DOC, '.md') if key in skills else None
        if text is None:
            return {'error': 'Skill is unavailable, not discovered, or exceeds the 1 MiB limit'}
        return dict(file=key, content=text)
    if args != ['list']:
        raise ValueError('invalid operation')
    if managed_only:
        return sorted(skills.values(), key=lambda x:(x['source'], x['name']))
    mcp, agents = [], {}
    for scope, base in [('global', AGENT), *((str(cwd), cwd / '.pi') for cwd in cwds)]:
        files = [base / 'mcp.json']
        if scope != 'global':
            files.append(base.parent / '.mcp.json')
        for mcp_file in files:
            if len(mcp) < MAX_ROWS:
                mcp.extend(mcp_rows(mcp_file, scope))
        if len(agents) >= MAX_ROWS:
            continue
        for file in children(base / 'agents'):
            if file.suffix != '.md':
                continue
            fm = frontmatter(file)
            if fm is not None:
                name = fm.get('name', file.stem)
                agents[(scope, name)] = dict(name=name, description=fm.get('description', ''), tools=fm.get('tools'), file=str(file), source=scope)
                if len(agents) >= MAX_ROWS:
                    break
    return dict(notes=['Skills and projects are bounded to the remote home directory and a sample of session headers.'],
                mcp=sorted(mcp[:MAX_ROWS], key=lambda x:(x['source'], x['name'])),
                agents=sorted(agents.values(), key=lambda x:(x['source'], x['name'])),
                skills=sorted(skills.values(), key=lambda x:(x['source'], x['name'])))


if __name__ == '__main__':
    try:
        print(json.dumps(main(), ensure_ascii=True))
    except (OSError, ValueError, TypeError, RecursionError):
        print('{"error":"Remote configuration could not be inventoried"}')
