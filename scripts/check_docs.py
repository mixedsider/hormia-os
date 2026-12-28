"""Check inline Markdown links without requesting URLs."""

import os
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote

READMES = {Path(f'README{suffix}.md') for suffix in ('', '.en', '.zh-CN', '.es', '.fr', '.ar', '.ru')}

LINK = re.compile(r'(!?)\[[^\[\]]*\]\(\s*(?:<([^>]*)>|((?:[^\s()]|\([^()]*\))+))(?:\s+"[^"]*")?\s*\)')


def prose(source):
    fence = ''
    for number, line in enumerate(source.read_text(encoding='utf-8').splitlines(), 1):
        if fence:
            if line.strip().startswith(fence) and not line.strip().strip(fence[0]):
                fence = ''
        elif match := re.match(r' {0,3}(`{3,}|~{3,})', line):
            fence = match.group(1)
        else:
            yield number, re.sub(r'`[^`]*`', '', line)


def check():
    tracked = subprocess.check_output(['git', 'ls-files', '-z']).decode().split('\0')
    files = {Path(name) for name in tracked if name and not Path(name).is_symlink()
             and Path(name).is_file()}
    errors = [f'Missing README: {name}' for name in sorted(READMES - files)]
    for source in sorted(files):
        if source.suffix.lower() != '.md':
            continue
        navigation = set()
        for number, line in prose(source):
            for image, angled, plain in LINK.findall(line):
                path = re.split(r'[?#]', angled or plain, maxsplit=1)[0]
                if not path or re.match(r'^(?:/|[a-zA-Z][\w+.-]*:)', path):
                    continue
                target = Path(os.path.normpath(source.parent / unquote(path)))
                if target not in files:
                    errors.append(f'{source}:{number}: missing file {target}')
                if number == 1 and not image:
                    navigation.add(target)
        if source in READMES:
            for missing in sorted(READMES - navigation):
                errors.append(f'{source}:1: missing language link to {missing}')
    return errors


if __name__ == '__main__':
    errors = check()
    if errors:
        print(*errors, sep='\n', file=sys.stderr)
        sys.exit(1)
    print(f'Markdown links and {len(READMES)} README languages OK')
