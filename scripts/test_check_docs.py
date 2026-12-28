import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


class DocumentationTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        subprocess.run(['git', 'init', '-q'], cwd=self.root, check=True)
        names = 'README.md README.en.md README.zh-CN.md README.es.md README.fr.md README.ar.md README.ru.md'.split()
        self.nav = ' '.join(f'[{name}]({name})' for name in names)
        for name in names:
            (self.root / name).write_text(self.nav, encoding='utf-8')
        (self.root / 'docs').mkdir()
        self.page = self.root / 'docs/page.md'

    def check_docs(self):
        subprocess.run(['git', 'add', '.'], cwd=self.root, check=True)
        script = Path(__file__).resolve().with_name('check_docs.py')
        return subprocess.run([sys.executable, script], cwd=self.root,
                              capture_output=True, text=True)

    def test_valid_links_and_examples(self):
        self.page.write_text(
            '[home](../README.md?lang=ko#top) [here](#title) [web](https://example.invalid)\n'
            '`[example](missing.md)`\n```md\n[example](missing.md)\n```\n', encoding='utf-8')
        result = self.check_docs()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_missing_language_link(self):
        nav = self.nav.replace('[README.ar.md](README.ar.md)', '![flag](README.ar.md)')
        (self.root / 'README.fr.md').write_text(nav + '\n' + self.nav, encoding='utf-8')
        result = self.check_docs()
        self.assertEqual(result.returncode, 1)
        self.assertIn('README.fr.md:1', result.stderr)
        self.assertIn('README.ar.md', result.stderr)

    def test_broken_link(self):
        self.page.write_text('[bad](../missing.md#section)', encoding='utf-8')
        result = self.check_docs()
        self.assertEqual(result.returncode, 1)
        self.assertIn('docs/page.md:1', result.stderr)
        self.assertIn('missing.md', result.stderr)
