import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
CHECKER = ROOT / 'scripts/check-docs/check.py'
NAV = ('[한국어](README.md) · [English](README.en.md) · '
       '[简体中文](README.zh-CN.md) · [Español](README.es.md) · '
       '[Français](README.fr.md) · [العربية](README.ar.md) · [Русский](README.ru.md)')
READMES = ('README.md', 'README.en.md', 'README.zh-CN.md', 'README.es.md',
           'README.fr.md', 'README.ar.md', 'README.ru.md')


class Fixture(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.env = {**os.environ, 'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': os.devnull}
        self.git('init', '-q')

    def git(self, *args):
        return subprocess.run(['git', *args], cwd=self.root, env=self.env,
                              text=True, capture_output=True, check=True).stdout.strip()

    def write(self, path, text):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding='utf-8')

    def commit(self):
        self.git('add', '--all')
        self.git('-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                 'commit', '-qm', 'fixture')
        return self.git('rev-parse', 'HEAD')

    def check(self, *args):
        result = subprocess.run([sys.executable, str(CHECKER), *args], cwd=self.root,
                                env=self.env, text=True, capture_output=True)
        self.assertEqual(result.stderr, '')
        return result

    def assert_problem(self, result, diagnostic):
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn(diagnostic, result.stdout)


class WhitespaceTest(Fixture):
    def test_clean_markdown_ignores_preexisting_and_non_markdown_whitespace(self):
        self.write('old.md', 'existing defect  \n')
        base = self.commit()
        self.write('docs/new.md', 'clean change\n')
        self.write('unrelated.txt', 'out of scope  \n')
        self.commit()
        result = self.check('whitespace', base)
        self.assertEqual(result.returncode, 0, result.stdout)

    def test_added_markdown_whitespace_identifies_file_line_and_reason(self):
        self.write('docs/new.md', 'clean baseline\n')
        base = self.commit()
        self.write('docs/new.md', 'clean baseline\ntrailing  \n')
        self.commit()
        result = self.check('whitespace', base)
        self.assert_problem(result, 'docs/new.md:2: trailing whitespace')
        self.assertNotIn('trailing  ', result.stdout)

    def test_plus_prefixed_file_keeps_diagnostic_without_printing_source_text(self):
        self.write('+moderation.md', '# Fixture\n')
        base = self.commit()
        self.write('+moderation.md', '# Fixture\n+not-a-file.md:4: trailing whitespace.  \n')
        self.commit()
        result = self.check('whitespace', base)
        self.assert_problem(result, '+moderation.md:2: trailing whitespace')
        self.assertNotIn('not-a-file.md', result.stdout)

    def test_reports_new_blank_line_at_eof(self):
        self.write('old.md', '# Fixture\n')
        base = self.commit()
        self.write('old.md', '# Fixture\n\n')
        self.commit()
        result = self.check('whitespace', base)
        self.assert_problem(result, 'old.md:2: new blank line at EOF')


class LinkTest(Fixture):
    def test_relative_paths_use_the_document_directory_and_tracked_tree(self):
        self.write('docs/Guide.MD',
                   '[home](../README.md#intro) [directory](../assets/)\n'
                   '![image](../assets/one%20two.svg?raw=1)\n'
                   '[title](../README.md "Home") [space](<../assets/one two.svg>)\n'
                   '[parens](../assets/diagram(v2).svg)\n'
                   '[local anchor](#intro) [external](https://example.invalid/missing)\n'
                   '[scheme](mailto:none@example.invalid) [site](//example.invalid/a)\n'
                   '`[sample](missing.md)`\n~~~md\n[sample](missing.md)\n~~~\n'
                   '[reference][ref]\n[ref]: missing.md\n')
        self.write('README.md', '# Intro\n')
        self.write('assets/one two.svg', '<svg/>\n')
        self.write('assets/diagram(v2).svg', '<svg/>\n')
        self.commit()
        (self.root / 'README.md').unlink()
        result = self.check('links')
        self.assertEqual(result.returncode, 0, result.stdout)

    def test_reports_missing_untracked_wrong_case_and_outside_targets(self):
        self.write('docs/guide.md',
                   '[missing](not-tracked.md)\n[case](../readme.md)\n'
                   '[escape](../../outside.md)\n![image](404.svg)\n')
        self.write('README.md', '# Root\n')
        self.commit()
        self.write('docs/not-tracked.md', '# Only in working tree\n')
        result = self.check('links')
        for line in (1, 2, 4):
            self.assert_problem(result, f'docs/guide.md:{line}: relative target does not exist')
        self.assert_problem(result, 'docs/guide.md:3: relative target escapes the repository')

    def test_backticks_in_comments_do_not_hide_broken_links_after_comments(self):
        self.write('docs/guide.md', '<!-- deliberate ` --> [bad](missing.md) `\n'
                   '`<!--` [another](missing.md)\n'
                   '<!-- comment with `\n[hidden](missing.md) -->\n')
        self.commit()
        result = self.check('links')
        for line in (1, 2):
            self.assert_problem(result, f'docs/guide.md:{line}: relative target does not exist')
        self.assertNotIn('docs/guide.md:4:', result.stdout)

    def test_quoted_link_titles_do_not_start_comments_or_code_spans(self):
        self.write('docs/guide.md', '[good](../README.md "<!-- `") [bad](missing.md)\n'
                   '[another](missing.md) `\n')
        self.write('README.md', '# Fixture\n')
        self.commit()
        result = self.check('links')
        for line in (1, 2):
            self.assert_problem(result, f'docs/guide.md:{line}: relative target does not exist')

    def test_escapes_embedded_runner_command_marker_in_filename(self):
        self.write('docs/guide##[warning]message.md', '[bad](missing.md)\n')
        self.commit()
        result = self.check('links')
        self.assert_problem(result, r'docs/guide##\x5bwarning]message.md:1: relative target')
        self.assertNotIn('##[', result.stdout)

    def test_mixed_indentation_is_code_without_hiding_real_prose(self):
        self.write('docs/guide.md',
                   ' \t[example](missing.md)\n'
                   '  \t[example](missing.md)\n'
                   '   \t<!-- [example](missing.md)\n'
                   '\n'
                   '   [broken prose link](missing.md)\n')
        self.commit()
        result = self.check('links')
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertEqual(result.stdout.splitlines(), [
            'docs/guide.md:5: relative target does not exist in HEAD',
        ])


class ReadmeTest(Fixture):
    def test_all_seven_readmes_have_complete_language_navigation(self):
        for path in READMES:
            self.write(path, f'{NAV}\n\n# Overview\n')
        self.commit()
        result = self.check('readmes')
        self.assertEqual(result.returncode, 0, result.stdout)

    def test_reports_incomplete_navigation_in_every_readme(self):
        for path in READMES:
            self.write(path, f'{NAV.replace("[한국어](README.md)", "[한국어](README.en.md)")}\n'
                             f'\n{NAV}\n')
        self.commit()
        result = self.check('readmes')
        for path in READMES:
            with self.subTest(path=path):
                self.assert_problem(result, f'{path}:1: missing language switch to README.md')

    def test_reports_missing_readme_and_rejects_image_as_language_switch(self):
        for path in READMES[:-1]:
            self.write(path, f'{NAV.replace("[English]", "![English]")}\n')
        self.commit()
        result = self.check('readmes')
        self.assert_problem(result, 'README.ru.md: required language README is missing')
        self.assert_problem(result, 'README.md:1: missing language switch to README.en.md')

    def test_hidden_navigation_does_not_count(self):
        for path in READMES:
            self.write(path, f'<!-- {NAV} -->\n')
        self.commit()
        result = self.check('readmes')
        self.assert_problem(result, 'README.md:1: missing language switch to README.en.md')
