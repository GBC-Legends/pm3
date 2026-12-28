#!/usr/bin/env python3
"""`pm3 init` end to end in a real terminal (pexpect): the questions, the
checks on each answer, the file it writes, and `pm3 apply` started from it.
Also changing a process of the file, `--yes`, and the refusal without a TTY."""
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
        return {p['name']: p for p in json.loads(self.run_cli('list', '--json').stdout)}

    def test_the_builder_writes_a_whole_file_and_applies_it(self):
        child = self.spawn()
        child.expect_exact('pm3 init')
        # A wrong name is caught on the spot, with the reason.
        self.answer(child, 'Process name', *['\x7f'] * 10, 'bad name!', ENTER)
        child.expect_exact("use letters, digits, '.', '_' or '-'")
        for key in ['\x7f'] * 10 + ['web', ENTER]:
            child.send(key)
            time.sleep(.05)
        self.answer(child, 'What to run?', ENTER)                       # ./run.sh, found in the project
        self.answer(child, 'Restart', ENTER)                            # Always
        self.answer(child, 'Memory limit', DOWN, DOWN, ENTER)           # 512M
        self.answer(child, 'Restart on a schedule', DOWN, ENTER)        # every night at 03:00
        child.expect_exact('next restarts')
        self.answer(child, 'Variables file', ENTER)                     # .env
        self.answer(child, 'Add another process?', ENTER)               # no
        child.expect_exact('format=4')
        child.expect_exact('pm3 apply --dry-run')
        child.expect(r'\+ │ web')
        self.answer(child, 'What next?', ENTER)                         # write and apply
        child.expect(pexpect.EOF, timeout=30)
        child.close()
        self.assertEqual(child.exitstatus, 0, (self.home/'init.out').read_text())

        text = (self.project/'infra.pm3.kdl').read_text()
        for line in ('process "web" format=4', 'exec "./run.sh"', 'cwd "."', 'max-memory "512M"',
                     'cron "0 3 * * *"', 'env-file "./.env"', 'stop-exit-codes #null', 'log-dir #null'):
            self.assertIn(line, text)
        self.assertEqual(self.run_cli('check', str(self.project/'infra.pm3.kdl')).returncode, 0)
        deadline = time.monotonic() + 10
        while self.processes().get('web', {}).get('status') != 'running':
            self.assertLess(time.monotonic(), deadline, self.processes())
            time.sleep(.1)
        plan = json.loads(self.run_cli('apply', str(self.project/'infra.pm3.kdl'), '--dry-run', '--json').stdout)
        self.assertEqual([e['change'] for e in plan['plan']], ['unchanged'])

        # Again: change the process; every answer starts at what the file says.
        child = self.spawn()
        self.answer(child, 'What now?', DOWN, ENTER)                    # Change web
        for prompt in ('Process name', 'What to run?', 'Restart', 'Memory limit',
                       'Restart on a schedule', 'Variables file', 'Add another process?'):
            self.answer(child, prompt, ENTER)
        self.answer(child, 'What next?', DOWN, ENTER)                   # only write it
        child.expect(pexpect.EOF)
        child.close()
        self.assertEqual(child.exitstatus, 0, (self.home/'init.out').read_text())
        self.assertEqual((self.project/'infra.pm3.kdl').read_text(), text)

    def test_cancel_writes_nothing(self):
        child = self.spawn()
        self.answer(child, 'Process name', ENTER)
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
        self.assertIn('process "shop" format=4', text)
        self.assertIn('exec "./run.sh"', text)
        self.assertIn('shop', self.processes())


if __name__ == '__main__':
    unittest.main(argv=[sys.argv[0], *options.tests], verbosity=2)
