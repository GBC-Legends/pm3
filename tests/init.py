#!/usr/bin/env python3
"""`pm3 init` end to end in a real terminal (pexpect): the five questions,
the checks on each answer, the minimal file it writes, and `pm3 up` started
from it. Also `--add`, `--yes`, and the refusal without a TTY."""
import argparse
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import time
import unittest

import pexpect

parser = argparse.ArgumentParser()
parser.add_argument('--cli', required=True)
parser.add_argument('--daemon', required=True)
parser.add_argument('tests', nargs='*')
options = parser.parse_args()
CLI, DAEMON = str(Path(options.cli).resolve()), str(Path(options.daemon).resolve())

WORKER = 'import time\nprint("worker up", flush=True)\nwhile True: time.sleep(1)\n'
DOWN, ENTER = '\x1b[B', '\r'


class Init(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='pm3-init-')
        self.home = Path(self.temp.name)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith('PM3_')}
        self.env.update(HOME=str(self.home), TERM='xterm-256color', NO_COLOR='1')
        self.output = (self.home/'daemon.log').open('w')
        self.daemon = subprocess.Popen([DAEMON], cwd=self.home, env=self.env,
                                       stdout=self.output, stderr=subprocess.STDOUT)
        self.addCleanup(self.cleanup)
        deadline = time.monotonic() + 15
        while self.run_cli('ping').returncode != 0:
            self.assertLess(time.monotonic(), deadline, 'daemon did not start')
            time.sleep(.05)
        self.project = self.home/'shop'
        self.project.mkdir()
        (self.project/'worker.py').write_text(WORKER)
        run = self.project/'run.sh'
        run.write_text(f'#!/bin/sh\nexec {sys.executable} -u worker.py\n')
        run.chmod(0o755)
        (self.project/'.env').write_text('GREETING=hi\n')

    def cleanup(self):
        self.run_cli('delete', 'all', '--yes')
        if self.daemon.poll() is None:
            self.daemon.send_signal(signal.SIGTERM)
            self.daemon.wait(timeout=20)
        self.output.close()
        self.temp.cleanup()

    def run_cli(self, *args, cwd=None):
        return subprocess.run([CLI, *args], env=self.env, cwd=cwd or self.home,
                              text=True, capture_output=True, timeout=30, stdin=subprocess.DEVNULL)

    def spawn(self, *args):
        child = pexpect.spawn(CLI, ['init', *args], cwd=str(self.project), env=self.env,
                              encoding='utf-8', timeout=15, dimensions=(50, 140))
        child.logfile_read = (self.home/'init.out').open('a')
        self.addCleanup(child.logfile_read.close)
        self.addCleanup(child.close, force=True)
        return child

    def answer(self, child, prompt, *keys):
        child.expect_exact(prompt)
        time.sleep(.2)  # let the prompt draw itself before the keys arrive
        for key in keys:
            child.send(key)
            time.sleep(.05)

    def processes(self):
        return {p['name']: p for p in json.loads(self.run_cli('list', '--flat', '--json').stdout)}

    def type_over(self, child, text):
        for key in ['\x7f'] * 12 + [text, ENTER]:
            child.send(key)
            time.sleep(.05)

    def test_five_questions_write_a_minimal_project_and_start_it(self):
        child = self.spawn()
        child.expect_exact('pm3 init')
        # A wrong name is caught on the spot, with the reason.
        self.answer(child, 'Project name')
        self.type_over(child, 'bad name!')
        child.expect_exact("use letters, digits, '.', '_' or '-'")
        self.type_over(child, 'shop')
        self.answer(child, 'What to run?', ENTER)                       # ./run.sh, found in the project
        self.answer(child, 'Is it a web application?', ENTER)           # no: no port found
        self.answer(child, 'How many instances?', DOWN, ENTER)          # one per core: a cluster
        self.answer(child, 'Also a job on a schedule?', DOWN, ENTER)    # every night at 03:00
        child.expect_exact('next runs')
        self.answer(child, 'What does the job run?')
        self.type_over(child, './run.sh')
        child.expect_exact('pm3 up --dry-run')
        child.expect(r'\+ │ shop')
        self.answer(child, 'What next?', ENTER)                         # start it now
        child.expect(pexpect.EOF, timeout=60)
        child.close()
        self.assertEqual(child.exitstatus, 0, (self.home/'init.out').read_text())

        text = (self.project/'infra.pm3.kdl').read_text()
        for line in ('project "shop"', 'cluster "shop" {', 'run "./run.sh"', 'instances ',
                     'env-file ".env"', 'job "nightly" {', 'schedule "0 3 * * *"', '// max-memory'):
            self.assertIn(line, text)
        for old in ('format=', 'cwd ', 'exec '):
            self.assertNotIn(old, text)
        self.assertEqual(self.run_cli('check', str(self.project/'infra.pm3.kdl')).returncode, 0)
        deadline = time.monotonic() + 10
        while self.processes().get('shop', {}).get('status') != 'running':
            self.assertLess(time.monotonic(), deadline, self.processes())
            time.sleep(.1)
        plan = json.loads(self.run_cli('up', '--dry-run', '--json', cwd=self.project).stdout)
        self.assertEqual({e['change'] for e in plan['plan']}, {'unchanged'})

        # A file that exists is added to only with --add.
        refused = self.run_cli('init', '--yes', cwd=self.project)
        self.assertEqual(refused.returncode, 1)
        self.assertIn('pm3 init --add', refused.stderr)
        child = self.spawn('--add')
        self.answer(child, 'Name', ENTER)                               # shop-2
        for prompt in ('What to run?', 'Is it a web application?', 'How many instances?',
                       'Also a job on a schedule?'):
            self.answer(child, prompt, ENTER)
        self.answer(child, 'What next?', DOWN, ENTER)                   # only write it
        child.expect(pexpect.EOF)
        child.close()
        self.assertEqual(child.exitstatus, 0, (self.home/'init.out').read_text())
        added = (self.project/'infra.pm3.kdl').read_text()
        self.assertTrue(added.startswith(text), added)
        self.assertIn('process "shop-2" {', added)

    def test_a_web_application_gets_its_port_and_a_check(self):
        (self.project/'.env').write_text('PORT=4321\n')
        child = self.spawn()
        self.answer(child, 'Project name', ENTER)
        self.answer(child, 'What to run?', ENTER)
        self.answer(child, 'Is it a web application?', ENTER)           # yes: PORT=4321 in .env
        self.answer(child, 'Port', ENTER)
        self.answer(child, 'How many instances?', ENTER)
        self.answer(child, 'Also a job on a schedule?', ENTER)
        self.answer(child, 'What next?', DOWN, ENTER)                   # only write it
        child.expect(pexpect.EOF)
        child.close()
        text = (self.project/'infra.pm3.kdl').read_text()
        self.assertIn('process "shop" {', text)
        self.assertIn('port 4321', text)
        self.assertIn('health "tcp:{port}"', text)

    def test_cancel_writes_nothing(self):
        child = self.spawn()
        self.answer(child, 'Project name', ENTER)
        child.sendcontrol('c')
        child.expect(pexpect.EOF)
        child.close()
        self.assertNotEqual(child.exitstatus, 0)
        self.assertFalse((self.project/'infra.pm3.kdl').exists())

    def test_yes_and_no_terminal(self):
        refused = self.run_cli('init', cwd=self.project)
        self.assertEqual(refused.returncode, 1)
        self.assertIn('needs a terminal', refused.stderr)
        self.assertIn('pm3 init --yes', refused.stderr)
        self.assertFalse((self.project/'infra.pm3.kdl').exists())
        done = self.run_cli('init', '--yes', cwd=self.project)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        text = (self.project/'infra.pm3.kdl').read_text()
        self.assertIn('project "shop"', text)
        self.assertIn('process "shop" {\n    run "./run.sh"', text)
        self.assertIn('shop', self.processes())


if __name__ == '__main__':
    unittest.main(argv=[sys.argv[0], *options.tests], verbosity=2)
