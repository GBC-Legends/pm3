#!/usr/bin/env python3
"""End-to-end Linux process lifecycle checks against real CLI/daemon binaries:
argument passing, SIGTERM-then-SIGKILL stops, automatic restarts, save/restore,
and the limits of the CLI port."""
import argparse
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import time
import unittest

parser = argparse.ArgumentParser()
parser.add_argument('--cli', required=True)
parser.add_argument('--daemon', required=True)
options = parser.parse_args()
CLI, DAEMON = str(Path(options.cli).resolve()), str(Path(options.daemon).resolve())

APP = r'''
import json, os, pathlib, signal, sys, time
home = pathlib.Path.home()
mode = sys.argv[1]
runs = home/'runs'
runs.write_text(str(int(runs.read_text() or 0) + 1) if runs.exists() else '1')
(home/'argv.json').write_text(json.dumps(sys.argv[2:]))
if mode == 'spam':
    for i in range(15000):
        print(f'line {i:06d} ' + 'x' * 88)
    sys.stdout.flush()
def term(*_):
    (home/'term').write_text('got SIGTERM')
    sys.exit(0)
signal.signal(signal.SIGTERM, signal.SIG_IGN if mode == 'stubborn' else term)
(home/'pid').write_text(str(os.getpid()))
while True: time.sleep(.05)
'''


class Lifecycle(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='pm3-lifecycle-')
        self.home = Path(self.temp.name)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith('PM3_')}
        self.env['HOME'] = str(self.home)
        self.env['PM3_RESTORE'] = '1'  # as the systemd unit does: revive saved configs at boot
        self.app = self.home/'app.py'
        self.app.write_text(APP)
        self.output = (self.home/'daemon.log').open('a')
        self.daemon = None
        self.addCleanup(self.cleanup)
        self.start_daemon()

    def start_daemon(self):
        self.daemon = subprocess.Popen([DAEMON], cwd=self.home, env=self.env,
                                       stdout=self.output, stderr=subprocess.STDOUT)
        self.wait_for(lambda: (self.home/'.pm3/config.proc').exists())
        self.wait_for(lambda: self.run_cli('ping').returncode == 0)

    def stop_daemon(self):
        self.daemon.send_signal(signal.SIGTERM)
        self.assertEqual(self.daemon.wait(timeout=25), 0, self.daemon_log())
        (self.home/'.pm3/config.proc').unlink(missing_ok=True)

    def cleanup(self):
        if self.daemon and self.daemon.poll() is None:
            self.daemon.kill()
            self.daemon.wait(timeout=5)
        pid_file = self.home/'pid'
        try:
            pid = int(pid_file.read_text())
            # Only the fixture app from this test's private HOME.
            if str(self.app).encode() in Path(f'/proc/{pid}/cmdline').read_bytes():
                os.kill(pid, signal.SIGKILL)
        except (ValueError, ProcessLookupError, FileNotFoundError):
            pass
        self.output.close()
        self.temp.cleanup()

    def daemon_log(self):
        self.output.flush()
        return (self.home/'daemon.log').read_text()

    def wait_for(self, predicate, timeout=15):
        deadline = time.monotonic()+timeout
        while time.monotonic() < deadline:
            if predicate():
                return
            if self.daemon and self.daemon.poll() is not None:
                self.fail('daemon exited:\n'+self.daemon_log())
            time.sleep(.05)
        self.fail('timed out:\n'+self.daemon_log())

    def run_cli(self, *args):
        return subprocess.run([CLI, *args], env=self.env, cwd=self.home,
                              text=True, capture_output=True, timeout=30)

    def cli(self, *args):
        result = self.run_cli(*args)
        self.assertEqual(result.returncode, 0, result.stdout+result.stderr)
        return result.stdout

    def start_app(self, mode='normal', *args):
        self.cli('start', sys.executable, '--name', 'probe', '--', '-u', str(self.app), mode, *args)
        self.wait_for(lambda: (self.home/'pid').exists())

    def app_pid(self):
        return int((self.home/'pid').read_text())

    def runs(self):
        p = self.home/'runs'
        return int(p.read_text()) if p.exists() else 0

    def status(self):
        out = self.cli('list')
        row = next(line for line in out.splitlines() if ' probe ' in line)
        return row

    def test_arguments_keep_spaces_and_empty_strings(self):
        self.start_app('normal', 'hello world', '', '--flag=a b')
        self.assertEqual(json.loads((self.home/'argv.json').read_text()),
                         ['hello world', '', '--flag=a b'])

    def test_stop_sends_sigterm_first(self):
        self.start_app()
        started = time.monotonic()
        self.cli('stop', 'probe')
        self.assertLess(time.monotonic()-started, 4)
        self.assertEqual((self.home/'term').read_text(), 'got SIGTERM')
        self.assertIn('STOPPED', self.status())

    def test_stubborn_app_is_killed_after_kill_timeout(self):
        self.start_app('stubborn')
        started = time.monotonic()
        self.cli('stop', 'probe')
        elapsed = time.monotonic()-started
        self.assertGreaterEqual(elapsed, 4.5)
        self.assertLess(elapsed, 12)
        self.assertFalse(Path(f'/proc/{self.app_pid()}').exists())

    def test_crashed_app_is_restarted_and_counted(self):
        self.start_app()
        first = self.app_pid()
        os.kill(first, signal.SIGKILL)
        self.wait_for(lambda: self.runs() == 2 and self.app_pid() != first)
        self.wait_for(lambda: 'RUNNING' in self.status())
        self.assertIn('│ 1 │', self.status())

    def test_save_keeps_desired_state_across_daemon_restart(self):
        self.start_app()
        os.kill(self.app_pid(), signal.SIGKILL)  # a crash must not mark it stopped
        self.wait_for(lambda: self.runs() == 2)
        self.cli('save')
        saved = json.loads((self.home/'.pm3/configs/probe.json').read_text())
        self.assertTrue(saved['active'])
        self.assertEqual(saved['exec_args'][-1], 'normal')

        self.stop_daemon()
        self.start_daemon()
        self.wait_for(lambda: self.runs() == 3)
        self.wait_for(lambda: 'RUNNING' in self.status())

        self.cli('stop', 'probe')
        self.cli('save')
        self.stop_daemon()
        self.start_daemon()
        time.sleep(1)
        self.assertEqual(self.runs(), 3)
        self.assertIn('STOPPED', self.status())

    def test_starting_an_existing_name_is_an_error(self):
        self.start_app()
        result = self.run_cli('start', sys.executable, '--name', 'probe', '--', str(self.app))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('already exists', result.stdout+result.stderr)


    def port(self):
        text = (self.home/'.pm3/config.proc').read_text()
        return int(next(l for l in text.splitlines() if l.startswith('port='))[5:])

    def closed_by_daemon(self, sock, timeout=5):
        sock.settimeout(timeout)
        try:
            return sock.recv(1) == b''
        except ConnectionResetError:
            return True
        except socket.timeout:
            return False

    def test_oversized_request_is_dropped(self):
        sock = socket.create_connection(('127.0.0.1', self.port()))
        try:
            sock.sendall(b'A' * (1024 * 1024 + 4096))
        except (BrokenPipeError, ConnectionResetError):
            pass
        self.assertTrue(self.closed_by_daemon(sock))
        sock.close()
        self.cli('ping')

    def test_connection_limit_and_request_timeout(self):
        idle = [socket.create_connection(('127.0.0.1', self.port())) for _ in range(64)]
        try:
            time.sleep(.3)
            extra = socket.create_connection(('127.0.0.1', self.port()))
            self.assertTrue(self.closed_by_daemon(extra, timeout=3), 'connection over the limit was kept')
            extra.close()
            # Clients that never send a request are dropped after 10 s.
            self.assertTrue(all(self.closed_by_daemon(s, timeout=15) for s in idle))
        finally:
            for s in idle:
                s.close()
        self.wait_for(lambda: self.run_cli('ping').returncode == 0)

    def test_log_tail_is_capped(self):
        self.start_app('spam')
        log = self.home/'.pm3/processes/probe/stdout.log'
        self.wait_for(lambda: log.exists() and log.read_text().count('\n') > 11000, timeout=30)
        # A file, not a pipe: an unread pipe would stall the CLI.
        with (self.home/'logs.out').open('w') as sink:
            logs = subprocess.Popen([CLI, 'logs', 'probe', '--lines', '50000'], env=self.env,
                                    cwd=self.home, stdout=sink, stderr=subprocess.STDOUT)
            time.sleep(4)
            logs.terminate()
            logs.wait(timeout=10)
        out = (self.home/'logs.out').read_text()
        shown = [l for l in out.splitlines() if 'line 0' in l]
        # The file may end in a partial line (buffered output is flushed in
        # 64 KiB blocks), which counts as one of the 10 000.
        self.assertIn(len(shown), (9999, 10000), out[-2000:])
        self.cli('ping')


if __name__ == '__main__':
    unittest.main(argv=[sys.argv[0]], verbosity=2)
