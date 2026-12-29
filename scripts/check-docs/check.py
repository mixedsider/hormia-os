import argparse
import os
import posixpath
import re
import subprocess
import sys
from urllib.parse import unquote


FENCE = re.compile(r'^ {0,3}(`{3,}|~{3,})(.*)$')
# A tab within the first four columns advances to column four.
INDENTED_CODE = re.compile(r'^(?: {4}| {0,3}\t)')
TOKEN = re.compile(
    r'(?P<comment><!--)|(?<!`)(?P<ticks>`+)(?!`).*?(?<!`)(?P=ticks)(?!`)|'
    r'(?P<link>(?<!\\)(?P<image>!?)\[(?P<label>(?:\\.|[^\[\]\\])*)\]\([ \t]*'
    r'(?:<(?P<angle>[^<>]*)>|(?P<plain>(?:[^\s()<>]|\([^\s()<>]*\))*))'
    r'''(?:[ \t]+(?:"[^"]*"|'[^']*'|\([^()]*\)))?[ \t]*\))'''
)
SCHEME = re.compile(r'^[A-Za-z][A-Za-z0-9+.-]*:')
REGULAR_FILE = {'100644', '100755'}
LANGUAGES = {
    '한국어': 'README.md',
    'English': 'README.en.md',
    '简体中文': 'README.zh-CN.md',
    'Español': 'README.es.md',
    'Français': 'README.fr.md',
    'العربية': 'README.ar.md',
    'Русский': 'README.ru.md',
}


def git(*args):
    return subprocess.run(['git', *args], capture_output=True,
                          env={**os.environ, 'LC_ALL': 'C'}, check=False)


def whitespace(base):
    if not re.fullmatch(r'[0-9a-f]{40}', base or ''):
        return ['Git: expected a full lowercase base commit SHA']
    result = git('-c', 'core.whitespace=blank-at-eol,blank-at-eof,space-before-tab',
                 'diff', '--no-color', '--no-ext-diff', '--no-textconv', '--check', base, 'HEAD',
                 '--', ':(glob,icase)**/*.md')
    if result.returncode == 0:
        return []
    if result.returncode != 2:
        return ['Git: could not check Markdown whitespace between the base and HEAD']
    problems = []
    skip_source = False
    for line in result.stdout.decode('utf-8', errors='replace').split('\n'):
        if skip_source:
            skip_source = False
            if line.startswith('+'):
                continue
        if diagnostic := re.fullmatch(r'.+:\d+: ([A-Za-z ,.-]+)', line):
            problems.append(line)
            # Git prints the added source line after inline whitespace diagnostics.
            skip_source = diagnostic[1].rstrip('.') not in {
                'new blank line at EOF', 'leftover conflict marker',
            }
    return problems or ['Git: Markdown diff failed whitespace validation']


def tree():
    result = git('ls-tree', '-rtz', 'HEAD')
    if result.returncode:
        raise ValueError('Git: could not list the HEAD tree')
    entries = {}
    for record in result.stdout.split(b'\0')[:-1]:
        meta, path = record.split(b'\t', 1)
        mode, _, oid = meta.decode('ascii').split(' ')
        entries[os.fsdecode(path)] = (mode, oid)
    return entries


def read_document(path, oid):
    result = git('cat-file', 'blob', oid)
    if result.returncode:
        raise ValueError(f'{path}: could not read Git blob')
    try:
        return result.stdout.decode('utf-8-sig').splitlines()
    except UnicodeDecodeError as error:
        raise ValueError(f'{path}: Markdown is not valid UTF-8') from error


def prose_links(lines):
    fence = None
    comment = False
    for number, line in enumerate(lines, 1):
        marker = FENCE.fullmatch(line)
        if fence:
            if (marker and marker[1][0] == fence[0] and len(marker[1]) >= len(fence)
                    and not marker[2].strip()):
                fence = None
        elif not comment and marker and (marker[1][0] != '`' or '`' not in marker[2]):
            fence = marker[1]
        elif comment or not INDENTED_CODE.match(line):
            offset = 0
            while offset < len(line):
                if comment:
                    end = line.find('-->', offset)
                    if end == -1:
                        break
                    comment = False
                    offset = end + 3
                elif token := TOKEN.search(line, offset):
                    comment = token['comment'] is not None
                    if token['link'] is not None:
                        yield number, token
                    offset = token.end()
                else:
                    break


def target_of(match):
    return match['angle'] if match['angle'] is not None else match['plain']


def relative_error(source, raw, entries):
    if not raw or raw.startswith(('/', '#', '?')) or SCHEME.match(raw):
        return None
    local = unquote(re.split('[?#]', raw, maxsplit=1)[0])
    target = posixpath.normpath(posixpath.join(posixpath.dirname(source), local))
    if target == '..' or target.startswith(('../', '/')):
        return 'relative target escapes the repository'
    if target != '.' and (target not in entries or (local.endswith('/') and
                         entries[target][0] != '040000')):
        return 'relative target does not exist in HEAD'
    return None


def links(entries):
    for path, (mode, oid) in entries.items():
        if mode not in REGULAR_FILE or not path.lower().endswith('.md'):
            continue
        for number, match in prose_links(read_document(path, oid)):
            if error := relative_error(path, target_of(match), entries):
                yield f'{path}:{number}: {error}'


def readmes(entries):
    for path in LANGUAGES.values():
        if path not in entries or entries[path][0] not in REGULAR_FILE:
            yield f'{path}: required language README is missing or not a regular file'
            continue
        lines = read_document(path, entries[path][1])
        navigation = {(match['label'], target_of(match))
                      for _, match in prose_links(lines[:1]) if not match['image']}
        for label, target in LANGUAGES.items():
            if (label, target) not in navigation:
                yield f'{path}:1: missing language switch to {target} ({label})'


def main():
    parser = argparse.ArgumentParser(description='Validate tracked repository Markdown.')
    parser.add_argument('check', choices=('whitespace', 'links', 'readmes'))
    parser.add_argument('base', nargs='?')
    args = parser.parse_args()
    try:
        if args.check == 'whitespace':
            problems = whitespace(args.base)
        elif args.check == 'links':
            problems = list(links(tree()))
        else:
            problems = list(readmes(tree()))
    except ValueError as error:
        problems = [str(error)]
    for problem in problems:
        safe = ''.join(char if char.isprintable() else ascii(char)[1:-1] for char in problem)
        safe = safe.replace('##[', r'##\x5b')
        print(f'./{safe}' if safe.lstrip().startswith('::') else safe)
    return int(bool(problems))


if __name__ == '__main__':
    sys.exit(main())
