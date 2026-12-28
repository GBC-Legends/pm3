#!/usr/bin/env python3
"""End-to-end Linux process lifecycle checks against real CLI/daemon binaries:
argument passing, SIGTERM-then-SIGKILL stops, automatic restarts, save/restore,
stable ids, strict KDL configs and their migration, isolated per-process .env
files, per-process metrics files, log rotation and framing, the limits of the
CLI port, detailed errors and per-process results, `pm3 import` from a
stand-in pm2, and infra.pm3.kdl: `pm3 apply`, `pm3 export`, `pm3 import --to`.

Names of tests after the options run only those (each has its own daemon and
HOME, so several runs can go side by side)."""
import argparse
import gzip
import json
import os
import re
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
parser.add_argument('tests', nargs='*', help='e.g. Lifecycle.test_apply_dry_run_changes_nothing')
options = parser.parse_args()
CLI, DAEMON = str(Path(options.cli).resolve()), str(Path(options.daemon).resolve())

APP = r'''
import json, os, pathlib, signal, subprocess, sys, time
home = pathlib.Path.home()
mode = sys.argv[1]
runs = home/'runs'
runs.write_text(str(int(runs.read_text() or 0) + 1) if runs.exists() else '1')
(home/'argv.json').write_text(json.dumps(sys.argv[2:]))
(home/'env.json').write_text(json.dumps({'greeting': os.environ.get('GREETING'), 'cwd': os.getcwd(),
                                         'leak': os.environ.get('LEAK_FROM_DAEMON'), 'keys': sorted(os.environ)}))
def hog(mb):
    block = bytearray(mb << 20)
    for i in range(0, len(block), 4096): block[i] = 1
    return block
if mode == 'exit':
    time.sleep(float(sys.argv[3]))
    sys.exit(int(sys.argv[2]))
if mode == 'memory':
    held = hog(int(sys.argv[2]))
if mode == 'tree':
    child = subprocess.Popen([sys.executable, '-c', 'import time\nb = bytearray(%s << 20)\n'
                              'for i in range(0, len(b), 4096): b[i] = 1\nwhile True: time.sleep(1)' % sys.argv[2]])
    (home/'child').write_text(str(child.pid))
if mode == 'say':
    print('hello'); print('second line', flush=True)
if mode == 'spam':
    for i in range(15000):
        print(f'line {i:06d} ' + 'x' * 88)
    sys.stdout.flush()
def term(*_):
    (home/'term').write_text('got SIGTERM')
    sys.exit(0)
signal.signal(signal.SIGTERM, signal.SIG_IGN if mode == 'stubborn' else term)
(home/'pid').write_text(str(os.getpid()))
if mode == 'chunky':
    while not (home/'go').exists(): time.sleep(.05)
    for i in range(20):
        sys.stdout.write(f'part{i}-'); sys.stdout.flush(); time.sleep(.03)
        sys.stdout.write(f'end{i}\n'); sys.stdout.flush()
    sys.stdout.write('prompt> '); sys.stdout.flush()
while True: time.sleep(.05)
'''

# A process of an infra file: notes every start with its arguments and variables.
WORKER = r'''
import json, os, signal, sys, time
with open(f'runs-{sys.argv[1]}', 'a') as f:
    f.write(json.dumps({'pid': os.getpid(), 'args': sys.argv[2:], 'env': dict(os.environ)}) + '\n')
if 'crash' in sys.argv: sys.exit('worker crashed on purpose')
if 'once' in sys.argv: sys.exit(0)
if 'slow' in sys.argv: signal.signal(signal.SIGTERM, lambda *_: (time.sleep(.3), sys.exit(0)))
while True: time.sleep(.05)
'''


class Lifecycle(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='pm3-lifecycle-')
        self.home = Path(self.temp.name)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith('PM3_')}
        self.env['HOME'] = str(self.home)
        self.env['PM3_RESTORE'] = '1'  # as the systemd unit does: revive saved configs at boot
        self.env['LEAK_FROM_DAEMON'] = 'x'  # must not reach managed processes
        self.env.update(LANG='C.UTF-8', LC_ALL='', TERM='xterm')  # the box-drawing look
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
        try:
            pid = int((self.home/'child').read_text())
            if b'bytearray' in Path(f'/proc/{pid}/cmdline').read_bytes():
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

    def proc(self, name='probe'):
        return next(p for p in json.loads(self.cli('list', '--json')) if p['name'] == name)

    def status(self):
        return self.proc()['status']

    def log_text(self, name='probe', path=None):
        """The stdout log file after the daemon has written its buffers."""
        self.run_cli('logs', name, '--nostream', '-n', '1')
        path = path or self.home/f'.pm3/processes/{name}/stdout.log'
        return path.read_text() if path.exists() else ''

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
        self.assertEqual('stopped', self.status())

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
        self.wait_for(lambda: self.status() == 'running')
        self.assertEqual(self.proc()['restarts'], 1)
        table = self.cli('list')
        self.assertIn('● running', table)
        self.assertIn('1 running', table)
        # A closed frame, every line as wide as the first.
        lines = table.splitlines()
        self.assertTrue(lines[0].startswith('┌─') and lines[-1].startswith('└─'), table)
        self.assertEqual({len(l) for l in lines}, {len(lines[0])}, table)
        self.assertRegex(table, r'│ ID │ NAME +│ STATUS +│ RST │')
        # Plain ASCII where the locale is not UTF-8 or the terminal is dumb.
        for env in ({'LANG': 'C', 'LC_ALL': ''}, {'TERM': 'dumb'}):
            plain = subprocess.run([CLI, 'list'], env={**self.env, **env}, cwd=self.home,
                                   capture_output=True, text=True, timeout=30).stdout
            self.assertTrue(plain.isascii() and plain.startswith('+---'), plain)
            self.assertIn('| * running', plain)

    def test_save_keeps_desired_state_across_daemon_restart(self):
        self.start_app()
        os.kill(self.app_pid(), signal.SIGKILL)  # a crash must not mark it stopped
        self.wait_for(lambda: self.runs() == 2)
        self.cli('save')
        saved = (self.home/'.pm3/configs/probe.kdl').read_text()
        self.assertIn('process "probe"', saved)
        self.assertIn('active #true', saved)
        self.assertIn(f'args "-u" "{self.app}" "normal"', saved)

        self.stop_daemon()
        self.start_daemon()
        self.wait_for(lambda: self.runs() == 3)
        self.wait_for(lambda: self.status() == 'running')

        self.cli('stop', 'probe')
        self.cli('save')
        self.stop_daemon()
        self.start_daemon()
        time.sleep(1)
        self.assertEqual(self.runs(), 3)
        self.assertEqual('stopped', self.status())

    def test_starting_an_existing_name_is_an_error(self):
        self.start_app()
        result = self.run_cli('start', sys.executable, '--name', 'probe', '--', str(self.app))
        self.assertNotEqual(result.returncode, 0)
        out = result.stdout+result.stderr
        self.assertIn("process 'probe' already exists and is running", out)
        self.assertIn('hint:', out)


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

    def describe(self, target='probe'):
        rows = {}
        for line in self.cli('describe', target).splitlines():
            # │ key        │ value │, long values wrap onto rows with no key.
            if line[:1] not in '│|':
                continue
            key, _, value = line[1:].rstrip(' │|').partition(' ' + line[0] + ' ')
            key, value = key.strip(), value.strip()
            if key:
                rows[key] = value
                last = key
            elif rows:
                rows[last] += ' ' + value
        return rows

    def test_ids_survive_save_and_daemon_restart(self):
        self.cli('start', '/bin/sleep', '--name', 'first', '--', '1000')
        self.start_app()
        probe_id = self.describe()['id']
        self.cli('delete', 'first')
        self.cli('save')
        self.stop_daemon()
        self.start_daemon()
        self.wait_for(lambda: self.runs() == 2)
        self.assertEqual(self.describe()['id'], probe_id)
        self.assertIn(f'process "probe" format=4 id={probe_id} {{', (self.home/'.pm3/configs/probe.kdl').read_text())
        self.cli('start', '/bin/sleep', '--name', 'later', '--', '1000')
        self.assertGreater(int(self.describe('later')['id']), int(probe_id))
        self.cli('delete', 'later')

    def test_env_cwd_and_describe(self):
        (self.home/'work dir').mkdir()
        self.cli('start', sys.executable, '--name', 'probe', '--env', 'GREETING=hi there',
                 '--cwd', 'work dir', '--', '-u', str(self.app), 'normal')
        self.wait_for(lambda: (self.home/'env.json').exists())
        seen = json.loads((self.home/'env.json').read_text())
        self.assertEqual(seen['greeting'], 'hi there')
        self.assertEqual(seen['cwd'], str(self.home/'work dir'))
        # Only what the .env file holds: no daemon variables.
        self.assertIsNone(seen['leak'])
        env_file = self.home/'.pm3/processes/probe/.env'
        self.assertEqual(oct(env_file.stat().st_mode & 0o777), '0o600')
        lines = [l for l in env_file.read_text().splitlines() if l and not l.startswith('#')]
        self.assertEqual(sorted(l.split('=', 1)[0] for l in lines), seen['keys'])
        self.assertIn('GREETING="hi there"', lines)
        self.assertIn('PYTHONUNBUFFERED=1', lines)
        info = self.describe()
        self.assertEqual(info['status'], 'running')
        self.assertIn('GREETING', info['env'].split(', '))
        self.assertEqual(info['env file'], str(env_file))
        self.assertNotIn('hi there', self.cli('describe', 'probe'))
        self.assertEqual(info['cwd'], str(self.home/'work dir'))
        self.assertTrue(info['stdout log'].endswith('.pm3/processes/probe/stdout.log'))
        self.assertNotEqual(self.run_cli('describe', 'nope').returncode, 0)

        # Edits to the file apply at the next start.
        env_file.write_text(env_file.read_text() + "GREETING='edited $HOME'\n")
        (self.home/'env.json').unlink()
        self.cli('restart', 'probe')
        self.wait_for(lambda: (self.home/'env.json').exists())
        self.assertEqual(json.loads((self.home/'env.json').read_text())['greeting'], 'edited $HOME')

        # A broken file stops the start with its line number.
        env_file.write_text('OK=1\nBROKEN\n')
        out = self.run_cli('restart', 'probe')
        self.assertIn('line 2', out.stdout+out.stderr+self.daemon_log())

    def test_older_configs_migrate_to_kdl_and_env_files(self):
        self.stop_daemon()
        configs = self.home/'.pm3/configs'
        (configs/'probe.json').write_text(json.dumps({
            'proc_name': 'probe', 'id': 7, 'exec_dir': str(self.home), 'exec_name': sys.executable,
            'exec_args': ['-u', str(self.app), 'normal'], 'env': {'GREETING': 'from json'},
            'active': True}))
        (self.home/'.pm3/metrics.db').write_text('old sqlite file')
        self.start_daemon()
        self.wait_for(lambda: (self.home/'env.json').exists())
        self.assertEqual(json.loads((self.home/'env.json').read_text())['greeting'], 'from json')
        self.assertFalse((configs/'probe.json').exists())
        self.assertIn('process "probe" format=4 id=7 {', (configs/'probe.kdl').read_text())
        self.assertNotIn('GREETING', (configs/'probe.kdl').read_text())
        self.assertFalse((self.home/'.pm3/metrics.db').exists())
        self.assertEqual(self.describe()['id'], '7')

    def test_files_written_by_0_3_still_load_and_are_upgraded(self):
        self.stop_daemon()
        configs = self.home/'.pm3/configs'
        configs.mkdir(parents=True, exist_ok=True)
        # 0.3 left out `max-log-size-mb` at its default (and `args` when empty).
        (configs/'probe.kdl').write_text(
            f'process "probe" id=9 {{\n    exec "{sys.executable}"\n'
            f'    args "-u" "{self.app}" "normal"\n    cwd "{self.home}"\n    active #true\n'
            '    restart autorestart=#true max-restarts=15 min-uptime-ms=1000\n    kill-timeout-ms 5000\n}\n')
        self.assertIn('0.3 format', self.cli('check'))
        self.start_daemon()
        self.wait_for(lambda: (self.home/'pid').exists())
        upgraded = (configs/'probe.kdl').read_text()
        self.assertIn('process "probe" format=4 id=9 {', upgraded)
        self.assertIn('max-log-size-mb 10', upgraded)
        self.assertEqual(self.describe()['id'], '9')

    def test_delete_ends_log_readers_and_drops_metrics(self):
        self.start_app()
        metrics = self.home/'.pm3/processes/probe/metrics.pm3m'
        self.wait_for(lambda: metrics.exists())
        # A fixed-size columnar ring: 16-byte header + 24 h of (u32, u16, u32).
        self.assertEqual(metrics.stat().st_size, 16 + 86400 * 10)
        self.assertEqual(metrics.read_bytes()[:5], b'PM3M\x01')
        self.wait_for(lambda: re.search(r'│ \d\d:\d\d:\d\d +│', self.cli('metrics', 'probe')), timeout=10)
        with (self.home/'logs.out').open('w') as sink:
            logs = subprocess.Popen([CLI, 'logs', 'probe'], env=self.env, cwd=self.home,
                                    stdout=sink, stderr=subprocess.STDOUT)
            time.sleep(1)
            self.cli('delete', 'probe')
            self.assertEqual(logs.wait(timeout=10), 0)
        self.wait_for(lambda: not metrics.exists())
        self.assertFalse((self.home/'.pm3/processes/probe/.env').exists())
        self.cli('ping')

    def test_logs_rotate_into_gzip_archives(self):
        self.cli('start', sys.executable, '--name', 'probe', '--max-size', '1', '--',
                 '-u', str(self.app), 'spam')
        logs = self.home/'.pm3/processes/probe'
        first = logs/'stdout.1.log.gz'
        self.wait_for(lambda: first.exists(), timeout=30)
        self.wait_for(lambda: not list(logs.glob('*.rotating')), timeout=30)
        with gzip.open(first, 'rt') as f:
            archived = f.read()
        self.assertTrue(archived.startswith('line 000000 '), archived[:100])
        self.assertLessEqual(len(archived), 1024 * 1024)
        self.assertLessEqual((logs/'stdout.log').stat().st_size, 1024 * 1024)
        self.assertIn('max 15 quick restarts', self.cli('describe', 'probe'))

    def test_live_logs_arrive_as_whole_lines(self):
        self.start_app('chunky')
        with (self.home/'logs.out').open('w') as sink:
            logs = subprocess.Popen([CLI, 'logs', 'probe'], env=self.env, cwd=self.home,
                                    stdout=sink, stderr=subprocess.STDOUT)
            time.sleep(1)
            (self.home/'go').touch()
            time.sleep(3)
            logs.terminate()
            logs.wait(timeout=10)
        out = (self.home/'logs.out').read_text()
        for i in range(20):
            self.assertIn(f'part{i}-end{i}', out)
        self.assertNotIn('part0-\n', out)
        self.assertIn('prompt>', out)


    def test_batch_results_and_detailed_errors(self):
        self.start_app()
        out = self.run_cli('stop', 'probe', 'prob')
        self.assertEqual(out.returncode, 1, out.stdout+out.stderr)
        self.assertIn('√ probe', out.stdout)
        self.assertIn('stopped in', out.stdout)
        self.assertIn("× prob  no process named 'prob'", out.stdout)
        self.assertIn("did you mean 'probe'?", out.stdout)
        self.assertIn('1 stopped, 1 failed', out.stdout)
        again = self.cli('stop', 'probe')
        self.assertIn('was not running', again)
        reply = json.loads(self.cli('restart', 'probe', '--json'))
        self.assertTrue(reply['ok'])
        self.assertEqual(reply['results'][0]['name'], 'probe')

        missing = self.run_cli('start', 'no-such-program-pm3')
        self.assertEqual(missing.returncode, 1)
        self.assertIn("command 'no-such-program-pm3' was not found", missing.stderr)
        self.assertIn('searched PATH', missing.stderr)
        err = json.loads(self.run_cli('describe', 'nope', '--json').stdout)
        self.assertFalse(err['ok'])
        self.assertIn('no process named', err['error']['message'])

    def test_crash_right_after_start_is_reported(self):
        out = self.run_cli('start', sys.executable, '--name', 'dies', '--', '-c',
                           "import sys; sys.stderr.write('boom: bad config\\n'); sys.exit(3)")
        text = out.stdout+out.stderr
        self.assertEqual(out.returncode, 1, text)
        self.assertIn('dies exited right after it started', text)
        self.assertIn('exit code', text)
        self.assertIn('boom: bad config', text)
        self.assertIn('pm3 logs dies', text)

    def test_start_by_name_starts_a_stopped_process(self):
        self.start_app()
        self.cli('stop', 'probe')
        self.assertIn('√ probe', self.cli('start', 'probe'))
        self.wait_for(lambda: self.runs() == 2)
        self.assertEqual(self.status(), 'running')
        again = self.run_cli('start', 'probe')
        self.assertEqual(again.returncode, 1)
        self.assertIn("'probe' is already running", again.stderr)

    def test_options_after_the_program_like_pm2(self):
        self.cli('start', sys.executable, '-u', str(self.app), 'normal', 'x y',
                 '--name', 'late', '--no-wait', '--', '--name', 'kept')
        self.wait_for(lambda: (self.home/'pid').exists())
        self.assertEqual(self.proc('late')['status'], 'running')
        self.assertEqual(json.loads((self.home/'argv.json').read_text()), ['x y', '--name', 'kept'])

    def test_logs_nostream_flags_and_raw(self):
        self.start_app('spam')
        log = self.home/'.pm3/processes/probe/stdout.log'
        started = time.monotonic()
        # The daemon flushes its buffer before the tail: no 15 s wait.
        out = self.cli('logs', 'probe', '--nostream', '-n', '5')
        self.assertLess(time.monotonic()-started, 5)
        lines = [l for l in out.splitlines() if 'line 0' in l]
        self.assertEqual(len(lines), 5, out)
        self.assertTrue(all(l.startswith('probe') and '│ line' in l for l in lines), out)
        raw = self.cli('logs', 'probe', '--nostream', '-n', '3', '--raw', '--out')
        self.assertTrue(all(l.startswith('line ') for l in raw.splitlines()), raw)
        self.assertEqual(self.cli('logs', 'probe', '--nostream', '--err').strip(), '')

    def test_strict_kdl_files_and_all_or_nothing_revive(self):
        self.start_app()
        self.cli('save')
        configs = self.home/'.pm3/configs'
        good = (configs/'probe.kdl').read_text()
        for key in ('exec', 'args', 'cwd', 'active', 'restart', 'kill-timeout-ms', 'max-log-size-mb'):
            self.assertIn(f'\n    {key}', good)
        self.assertIn('√ probe.kdl', self.cli('check'))

        # A lost line is an error, not a default.
        (configs/'probe.kdl').write_text(''.join(l for l in good.splitlines(True) if 'kill-timeout-ms' not in l))
        out = self.run_cli('revive')
        self.assertEqual(out.returncode, 1, out.stdout)
        self.assertIn('nothing was changed', out.stderr)
        self.assertIn("missing 'kill-timeout-ms'", out.stderr)
        self.assertEqual(self.runs(), 1)  # still the first run
        self.assertEqual(self.status(), 'running')
        check = self.run_cli('check')
        self.assertEqual(check.returncode, 1)
        self.assertIn("missing 'kill-timeout-ms'", check.stdout)

        # One process per file, named after it.
        (configs/'probe.kdl').unlink()
        (configs/'other.kdl').write_text(good)
        self.assertIn('other.kdl', self.run_cli('check').stdout)

        (configs/'other.kdl').unlink()
        (configs/'probe.kdl').write_text(good)
        revived = self.cli('revive')
        self.assertIn('√ probe', revived)
        self.assertIn('revived', revived)
        self.wait_for(lambda: self.runs() == 2)

    def test_import_from_pm2_stops_moves_and_rolls_back(self):
        calls = self.home/'pm2-calls'
        apps = [
            {'name': 'web', 'pm_id': 0, 'pm2_env': {
                'pm_exec_path': str(self.app), 'pm_cwd': str(self.home), 'exec_interpreter': sys.executable,
                'node_args': ['-u'], 'args': ['normal', 'a b'], 'status': 'online', 'exec_mode': 'fork_mode',
                'kill_timeout': 3000, 'env': {'GREETING': 'from pm2', 'PM2_HOME': '/x', 'web': '{}'}}},
            {'name': 'broken', 'pm_id': 1, 'pm2_env': {
                'pm_exec_path': str(self.home/'missing.py'), 'pm_cwd': str(self.home),
                'exec_interpreter': sys.executable, 'args': [], 'status': 'online', 'env': {}}},
        ]
        fake = self.home/'fake-pm2'
        fake.write_text(f"""#!{sys.executable}
import sys
if sys.argv[1] == 'jlist':
    print('>>>> In-memory PM2 is out-of-date')
    print({json.dumps(json.dumps(apps))})
else:
    open({str(calls)!r}, 'a').write(' '.join(sys.argv[1:]) + '\\n')
""")
        fake.chmod(0o755)
        plan = self.cli('import', '--pm2', str(fake), '--dry-run')
        self.assertIn('exec "', plan)
        self.assertIn('GREETING', plan)
        self.assertFalse(calls.exists())

        out = self.run_cli('import', '--pm2', str(fake), '--yes')
        text = out.stdout+out.stderr
        self.assertEqual(out.returncode, 1, text)  # 'broken' failed
        self.assertIn('√ web', text)
        self.assertIn('stopped in PM2', text)
        self.assertIn('× broken', text)
        self.assertIn('rolled back', text)
        self.assertEqual(calls.read_text().split('\n')[:-1], ['stop 0', 'stop 1', 'restart 1'])
        self.wait_for(lambda: (self.home/'pid').exists())
        self.assertEqual(json.loads((self.home/'env.json').read_text())['greeting'], 'from pm2')
        self.assertEqual(json.loads((self.home/'argv.json').read_text()), ['a b'])
        names = [p['name'] for p in json.loads(self.cli('list', '--json'))]
        self.assertEqual(names, ['web'])
        self.assertIn('kill-timeout-ms 3000', (self.home/'.pm3/configs/web.kdl').read_text())
        env = (self.home/'.pm3/processes/web/.env').read_text()
        self.assertNotIn('PM2_HOME', env)

    # --- infra.pm3.kdl ---

    def project(self, name='shop'):
        """A project directory with worker.py and env files."""
        project = self.home/name
        project.mkdir()
        (project/'worker.py').write_text(WORKER)
        (project/'.env').write_text('GREETING=dev\nTOKEN=dev-secret\n')
        (project/'.env.production').write_text('GREETING=prod\nTOKEN=prod-secret\n')
        # Runs before cleanup(), which kills the daemon and would orphan them.
        self.addCleanup(self.run_cli, 'delete', 'all', '--yes')
        return project

    def block(self, name, args='', format=4, **settings):
        lines = {'exec': f'"{sys.executable}"', 'args': f'"-u" "worker.py" "{name}" {args}'.rstrip(), 'cwd': '"."',
                 'active': '#true', 'restart': 'autorestart=#true max-restarts=15 min-uptime-ms=1000 delay-ms=0',
                 'stop-exit-codes': '#null', 'kill-timeout-ms': '5000', 'max-memory': '#null', 'cron': '#null',
                 'max-log-size-mb': '10', 'log-timestamps': '#false', 'log-dir': '#null', 'env-file': '".env"'}
        if format == 3:
            lines['restart'] = lines['restart'].replace(' delay-ms=0', '')
            for key in ('stop-exit-codes', 'max-memory', 'cron', 'log-timestamps', 'log-dir'):
                del lines[key]
        lines.update({k.replace('_', '-'): v for k, v in settings.items()})
        return (f'process "{name}" format={format} {{\n'
                + ''.join(f'    {k} {v}\n' for k, v in lines.items() if v is not None) + '}\n')

    def write_infra(self, project, *blocks):
        (project/'infra.pm3.kdl').write_text(''.join(blocks))

    def apply(self, project, *args):
        return self.run_cli('apply', str(project/'infra.pm3.kdl'), *args)

    def apply_json(self, project, *args):
        result = self.apply(project, '--json', *args)
        reply = json.loads(result.stdout)
        self.assertEqual(result.returncode, 0 if reply['ok'] else 1, result.stdout+result.stderr)
        return reply

    def changes(self, reply):
        return {e['name']: e['change'] for e in reply['plan']}

    def worker_runs(self, project, name):
        path = project/f'runs-{name}'
        return [json.loads(l) for l in path.read_text().splitlines()] if path.exists() else []

    def wait_runs(self, project, name, count):
        self.wait_for(lambda: len(self.worker_runs(project, name)) >= count)
        runs = self.worker_runs(project, name)
        self.assertEqual(len(runs), count)
        return runs[-1]

    def state(self):
        """Everything apply may change: processes, saved files, .env files."""
        files = {str(p): p.read_text() for pattern in ('configs/*', 'processes/*/.env')
                 for p in (self.home/'.pm3').glob(pattern)}
        return [(p['id'], p['name'], p['pid']) for p in json.loads(self.cli('list', '--json'))], files

    def test_apply_creates_then_changes_nothing(self):
        project = self.project()
        self.write_infra(project, self.block('api', '"a b" ""'), self.block('jobs', active='#false', env_file='#null'))
        out = self.apply(project)
        self.assertEqual(out.returncode, 0, out.stdout+out.stderr)
        self.assertRegex(out.stdout, r'\+ │ api +│ new · env \.env \(GREETING, TOKEN\)')
        self.assertRegex(out.stdout, r'\+ │ jobs +│ new, not started')
        self.assertIn('√ api', out.stdout)
        self.assertNotIn('secret', out.stdout+out.stderr)
        run = self.wait_runs(project, 'api', 1)
        self.assertEqual(run['args'], ['a b', ''])
        self.assertEqual((run['env']['GREETING'], run['env']['TOKEN']), ('dev', 'dev-secret'))
        self.assertNotIn('LEAK_FROM_DAEMON', run['env'])
        self.assertEqual(self.proc('jobs')['status'], 'stopped')
        self.assertFalse((project/'runs-jobs').exists())

        saved = (self.home/'.pm3/configs/api.kdl').read_text()
        self.assertIn(f'infra-file "{project}/infra.pm3.kdl"', saved)
        self.assertIn(f'env-file "{project}/.env"', saved)
        self.assertNotIn('secret', saved)
        self.assertEqual((self.home/'.pm3/processes/api/.env').stat().st_mode & 0o777, 0o600)
        self.assertIn('infra file', self.cli('describe', 'api'))

        before = self.state()
        for args in ([], ['--prune']):
            reply = self.apply_json(project, *args)
            self.assertEqual(self.changes(reply), {'api': 'unchanged', 'jobs': 'unchanged'})
            self.assertEqual(reply['results'], [])
        self.assertIn('nothing to do', self.apply(project).stdout)
        # From the project directory, without naming the file.
        here = subprocess.run([CLI, 'apply'], env=self.env, cwd=project, text=True, capture_output=True, timeout=30)
        self.assertEqual(here.returncode, 0, here.stderr)
        self.assertEqual(self.state(), before)
        self.assertEqual(len(self.worker_runs(project, 'api')), 1)
        # New code, same definition.
        reply = self.apply_json(project, '--restart')
        self.assertEqual([r['name'] for r in reply['results']], ['api'])
        self.wait_runs(project, 'api', 2)

    def test_apply_dry_run_changes_nothing(self):
        project = self.project()
        self.write_infra(project, self.block('api'))
        before = self.state()
        out = self.apply(project, '--dry-run')
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertRegex(out.stdout, r'\+ │ api ')
        self.assertIn('dry run: nothing was changed', out.stdout)
        self.assertEqual(self.state(), before)
        self.apply_json(project)
        self.write_infra(project, self.block('api', kill_timeout_ms='1234'))
        before = self.state()
        reply = self.apply_json(project, '--dry-run', '--prune', '--restart')
        self.assertEqual(self.changes(reply), {'api': 'update'})
        self.assertNotIn('results', reply)
        self.assertEqual(self.state(), before)
        self.assertEqual(len(self.worker_runs(project, 'api')), 1)

    def test_apply_restarts_only_what_changed(self):
        project = self.project()
        self.write_infra(project, self.block('api'), self.block('web'))
        self.apply_json(project)
        self.wait_runs(project, 'api', 1)
        web = self.proc('web')
        api_id = self.proc('api')['id']
        self.write_infra(project, self.block('api', '"--port" "3000"', kill_timeout_ms='7000'), self.block('web'))
        out = self.apply(project)
        self.assertEqual(out.returncode, 0, out.stdout+out.stderr)
        self.assertRegex(out.stdout, r'~ │ api \(\d+\) +│ changed, restarts')
        self.assertRegex(out.stdout, r'args +"-u" "worker.py" "api" → "-u" "worker.py" "api" "--port" "3000"')
        self.assertRegex(out.stdout, r'kill-timeout-ms +5000 → 7000')
        self.assertRegex(out.stdout, r'= │ web \(\d+\) +│ unchanged')
        self.assertEqual(self.wait_runs(project, 'api', 2)['args'], ['--port', '3000'])
        self.assertEqual((self.proc('web')['pid'], self.proc('api')['id']), (web['pid'], api_id))
        self.assertIn('kill-timeout-ms 7000', (self.home/'.pm3/configs/api.kdl').read_text())
        # The file is the truth about running and stopped, too.
        self.cli('stop', 'web')
        out = self.apply(project).stdout
        self.assertRegex(out, r'active +#false → #true')
        self.assertEqual(self.proc('web')['status'], 'running')
        self.write_infra(project, self.block('api', active='#false'), self.block('web'))
        self.apply_json(project)
        self.assertEqual(self.proc('api')['status'], 'stopped')

    def test_apply_refuses_an_invalid_file_as_a_whole(self):
        project = self.project()
        self.write_infra(project, self.block('api'))
        self.apply_json(project)
        before = self.state()
        self.write_infra(project,
                         self.block('api', kill_timeout_ms=None),
                         self.block('new', cwd='"nowhere"', env_file='".env.missing"'),
                         self.block('fine'))
        for args in ([], ['--dry-run'], ['--prune']):
            out = self.apply(project, *args)
            self.assertEqual(out.returncode, 1)
            self.assertIn("(3 problems); nothing was changed", out.stderr)
            self.assertIn('line 1 ', out.stderr)
            self.assertIn("missing 'kill-timeout-ms'", out.stderr)
            self.assertIn("new: 'cwd' is not a directory", out.stderr)
            self.assertIn('.env.missing does not exist', out.stderr)
        self.assertEqual(len(json.loads(self.apply(project, '--json').stdout)['error']['details']), 3)
        check = self.run_cli('check', str(project/'infra.pm3.kdl'))
        self.assertEqual(check.returncode, 1, check.stdout)
        whole = self.block('api')
        (project/'infra.pm3.kdl').write_text(whole[:len(whole)//2])
        self.assertEqual(self.apply(project).returncode, 1)
        self.assertEqual(self.state(), before)
        self.assertEqual(self.run_cli('apply', 'nothing-here.kdl').returncode, 1)

    def test_apply_prunes_only_its_own_processes(self):
        shop, blog = self.project('shop'), self.project('blog')
        self.write_infra(shop, self.block('api'), self.block('old'))
        self.write_infra(blog, self.block('blog'))
        self.start_app()
        self.apply_json(shop)
        self.apply_json(blog)
        self.write_infra(shop, self.block('api'))
        out = self.apply(shop).stdout
        self.assertRegex(out, r'\? │ old \(\d+\) +│ not in the file any more: kept')
        self.assertEqual(self.proc('old')['status'], 'running')
        others = [self.proc(n) ['pid'] for n in ('probe', 'blog', 'api')]
        self.assertRegex(self.apply(shop, '--prune', '--dry-run').stdout, r'- │ old \(\d+\) +│ not in the file')
        self.assertEqual(self.proc('old')['status'], 'running')
        old = self.worker_runs(shop, 'old')[-1]['pid']
        reply = self.apply_json(shop, '--prune')
        self.assertEqual(self.changes(reply), {'api': 'unchanged', 'old': 'remove'})
        names = [p['name'] for p in json.loads(self.cli('list', '--json'))]
        self.assertEqual(sorted(names), ['api', 'blog', 'probe'])
        self.assertEqual([self.proc(n)['pid'] for n in ('probe', 'blog', 'api')], others)
        self.assertFalse(Path(f'/proc/{old}').exists())
        self.assertFalse((self.home/'.pm3/configs/old.kdl').exists())
        self.assertFalse((self.home/'.pm3/processes/old/.env').exists())

    def test_apply_refuses_taken_names_unless_adopting(self):
        shop, blog = self.project('shop'), self.project('blog')
        self.start_app()
        self.write_infra(blog, self.block('web'))
        self.apply_json(blog)
        self.write_infra(shop, self.block('probe'), self.block('web'), self.block('api'))
        before = self.state()
        out = self.apply(shop)
        self.assertEqual(out.returncode, 1)
        self.assertIn('2 process names are already taken; nothing was changed', out.stderr)
        self.assertIn('it was started by hand', out.stderr)
        self.assertIn(f'it belongs to {blog}/infra.pm3.kdl', out.stderr)
        self.assertIn('pm3 apply --adopt', out.stderr)
        self.assertEqual(self.state(), before)
        reply = self.apply_json(shop, '--adopt')
        self.assertEqual(self.changes(reply), {'probe': 'update', 'web': 'update', 'api': 'create'})
        self.wait_runs(shop, 'probe', 1)
        self.assertEqual(self.changes(self.apply_json(shop)), dict.fromkeys(['probe', 'web', 'api'], 'unchanged'))
        # blog lost it, and pruning there does not reach into shop.
        self.assertEqual(self.apply(blog).returncode, 1)

    def test_apply_env_files_and_variants(self):
        project = self.project()
        self.write_infra(project, self.block('api'))
        self.apply_json(project)
        self.wait_runs(project, 'api', 1)
        out = self.apply(project, '--env', 'production')
        self.assertIn('--env production', out.stdout)
        self.assertRegex(out.stdout, r'env-file +"[^"]*/\.env" →[\s│]+"[^"]*/\.env\.production"')
        self.assertRegex(out.stdout, r'variables +~GREETING ~TOKEN')
        self.assertNotIn('secret', out.stdout+out.stderr)
        self.assertEqual(self.wait_runs(project, 'api', 2)['env']['GREETING'], 'prod')
        self.assertEqual(self.changes(self.apply_json(project, '--env', 'production')), {'api': 'unchanged'})
        # Only the contents change: still a change, with a restart.
        (project/'.env.production').write_text('GREETING=prod\nPORT=1\n')
        reply = self.apply_json(project, '--env', 'production')
        self.assertEqual(reply['plan'][0]['env'], {'added': ['PORT'], 'changed': [], 'removed': ['TOKEN']})
        env = self.wait_runs(project, 'api', 3)['env']
        self.assertEqual(env['PORT'], '1')
        self.assertNotIn('TOKEN', env)
        # A missing variant is an error, never the base file instead.
        out = self.apply(project, '--env', 'staging')
        self.assertEqual(out.returncode, 1)
        self.assertIn('.env.staging does not exist', out.stderr)
        (project/'.env').write_text('NOT A VARIABLE\n')
        self.assertIn('line 1: expected KEY=value', self.apply(project).stderr)
        self.assertEqual(len(self.worker_runs(project, 'api')), 3)

    def test_apply_survives_a_daemon_restart(self):
        project = self.project()
        self.start_app()  # never saved: gone after the restart
        self.write_infra(project, self.block('api'), self.block('old'), self.block('jobs', active='#false'))
        self.apply_json(project)
        self.wait_runs(project, 'api', 1)
        ids = {n: self.proc(n)['id'] for n in ('api', 'old', 'jobs')}
        self.stop_daemon()
        self.start_daemon()
        self.wait_runs(project, 'api', 2)
        self.assertEqual({p['name']: p['id'] for p in json.loads(self.cli('list', '--json'))}, ids)
        self.assertEqual(self.proc('jobs')['status'], 'stopped')
        self.assertEqual(set(self.changes(self.apply_json(project)).values()), {'unchanged'})
        self.assertEqual(len(self.worker_runs(project, 'api')), 2)
        # Ownership came back too.
        self.write_infra(project, self.block('api'), self.block('jobs', active='#false'))
        self.assertEqual(self.changes(self.apply_json(project, '--prune'))['old'], 'remove')
        self.cli('save')
        self.cli('revive')
        self.assertEqual(set(self.changes(self.apply_json(project)).values()), {'unchanged'})

    def test_apply_reports_crashes_and_starts_them_again(self):
        project = self.project()
        never = 'autorestart=#false max-restarts=0 min-uptime-ms=0 delay-ms=0'
        self.write_infra(project, self.block('bad', '"crash"', restart='autorestart=#true max-restarts=0 min-uptime-ms=1000 delay-ms=0'),
                         self.block('job', '"once"', restart=never), self.block('api'))
        out = self.apply(project)
        self.assertEqual(out.returncode, 1, out.stdout)
        self.assertIn('× bad', out.stdout)
        self.assertIn('worker crashed on purpose', out.stdout)
        self.assertIn('√ job', out.stdout)  # ran to its end, as it should
        self.assertIn('√ api', out.stdout)
        # Not running is not "nothing to do"; a finished job is.
        reply = self.apply_json(project)
        self.assertFalse(reply['ok'])
        self.assertEqual([r['name'] for r in reply['results']], ['bad'])
        self.assertEqual(len(self.worker_runs(project, 'bad')), 2)
        self.assertEqual(len(self.worker_runs(project, 'job')), 1)

    def test_apply_changes_nothing_when_a_file_cannot_be_written(self):
        project = self.project()
        self.write_infra(project, self.block('api'), self.block('web'))
        self.apply_json(project)
        before = self.state()
        self.write_infra(project, self.block('api', kill_timeout_ms='1'), self.block('web', kill_timeout_ms='1'),
                         self.block('new'))
        # The second definition cannot be written: its temporary name is a directory.
        blocker = self.home/'.pm3/configs/.web.kdl.tmp'
        blocker.mkdir()
        out = self.apply(project)
        self.assertEqual(out.returncode, 1)
        self.assertIn('cannot write the new definitions; nothing was changed', out.stderr)
        blocker.rmdir()
        self.assertEqual(self.state(), before)
        self.assertEqual(list((self.home/'.pm3').rglob('*.tmp')), [])
        self.assertEqual(self.changes(self.apply_json(project)), {'api': 'update', 'web': 'update', 'new': 'create'})

    def test_two_applies_at_once_leave_one_copy(self):
        project = self.project()
        self.write_infra(project, self.block('api', '"slow"'))
        self.apply_json(project)
        both = [subprocess.Popen([CLI, 'apply', str(project/'infra.pm3.kdl'), '--restart', '--no-wait'], env=self.env,
                                 cwd=self.home, stdout=subprocess.DEVNULL) for _ in range(4)]
        self.assertEqual([p.wait(timeout=30) for p in both], [0]*4)
        pid = self.proc('api')['pid']
        self.wait_for(lambda: pid in [r['pid'] for r in self.worker_runs(project, 'api')])
        time.sleep(.5)  # a second copy would have written its line by now
        alive = [r['pid'] for r in self.worker_runs(project, 'api') if Path(f"/proc/{r['pid']}").exists()]
        self.assertEqual(alive, [pid])

    def test_files_of_0_4_and_0_5_work_and_are_kept_until_saved(self):
        self.start_app()
        self.cli('save')
        saved = self.home/'.pm3/configs/probe.kdl'
        now = saved.read_text()
        self.assertIn('format=4', now)
        self.assertIn('infra-file #null', now)
        new_lines = ('stop-exit-codes', 'max-memory', 'cron', 'log-timestamps', 'log-dir')
        for format, gone in [(3, new_lines), (2, new_lines + ('env-file', 'infra-file'))]:
            with self.subTest(format=format):
                self.stop_daemon()
                old = ''.join(l for l in now.replace('format=4', f'format={format}')
                              .replace(' delay-ms=0', '').splitlines(True)
                              if not l.strip().startswith(gone))
                saved.write_text(old)
                self.assertIn('√ probe.kdl', self.cli('check'))
                self.start_daemon()
                self.assertEqual(self.proc()['status'], 'running')
                # The installer may roll back, and older releases cannot read format 4.
                self.assertEqual(saved.read_text(), old)
                self.cli('save')
                self.assertEqual(saved.read_text(), now)

    def test_export_and_adopt_keep_the_processes_as_they_are(self):
        project = self.project()
        self.cli('start', sys.executable, '--name', 'api', '--cwd', str(project), '-e', 'TOKEN=the secret',
                 '--', '-u', str(project/'worker.py'), 'api')
        self.cli('start', sys.executable, '--name', 'other', '--cwd', str(project), '--', '-u', 'worker.py', 'other')
        self.wait_runs(project, 'api', 1)
        file = project/'infra.pm3.kdl'
        out = self.cli('export', str(file))
        self.assertIn('.env.api does not exist yet; it needs: TOKEN', out)
        text = file.read_text()
        self.assertNotIn('secret', text+out)
        self.assertIn('cwd "."', text)
        self.assertIn('args "-u" "./worker.py" "api"', text)
        self.assertIn('env-file "./.env.api"', text)
        self.assertIn('env-file #null', text)  # 'other' has only what every process gets
        # The variables cannot get lost: apply insists on the file.
        self.assertIn('.env.api does not exist', self.apply(project, '--adopt').stderr)
        again = self.run_cli('export', str(file), '--with-env')
        self.assertEqual(again.returncode, 1)
        self.assertIn('already exists; nothing was written', again.stderr)
        self.assertFalse((project/'.env.api').exists())
        self.cli('export', str(file), '--with-env', '--force')
        self.assertEqual((project/'.env.api').read_text().splitlines()[1:], ['TOKEN="the secret"'])
        self.assertEqual((project/'.env.api').stat().st_mode & 0o777, 0o600)

        reply = self.apply_json(project, '--adopt')
        self.assertEqual(self.changes(reply), {'api': 'update', 'other': 'update'})
        self.assertTrue(all(e['env'] == {'added': [], 'changed': [], 'removed': []} for e in reply['plan']))
        self.assertEqual(self.wait_runs(project, 'api', 2)['env']['TOKEN'], 'the secret')
        self.assertEqual(self.changes(self.apply_json(project)), {'api': 'unchanged', 'other': 'unchanged'})
        only = self.cli('export', '-', '--only', 'other')
        self.assertIn('process "other"', only)
        self.assertNotIn('process "api"', only)
        self.assertEqual(self.run_cli('export', '-', '--only', 'othr').returncode, 1)

    def test_import_to_a_file_starts_nothing(self):
        project = self.project()
        app = lambda name, script: {'name': name, 'pm2_env': {
            'pm_exec_path': str(script), 'pm_cwd': str(project), 'exec_interpreter': sys.executable,
            'args': [name], 'status': 'online', 'env': {'TOKEN': 'pm2-secret', 'PM2_HOME': '/x'}}}
        dump = self.home/'dump.pm2'
        dump.write_text(json.dumps([app('api', project/'worker.py')]))
        file = project/'infra.pm3.kdl'
        out = self.cli('import', '--from', str(dump), '--to', str(file), '--with-env')
        self.assertNotIn('secret', out+file.read_text())
        self.assertIn('args "./worker.py" "api"', file.read_text())
        self.assertEqual((project/'.env.api').read_text().splitlines()[1:], ['TOKEN=pm2-secret'])
        self.assertEqual(json.loads(self.cli('list', '--json')), [])
        self.assertFalse((project/'runs-api').exists())
        self.apply_json(project)
        self.assertEqual(self.wait_runs(project, 'api', 1)['env']['TOKEN'], 'pm2-secret')

    # --- 0.6: process trees, restart rules, schedules, log settings -------

    def test_memory_and_cpu_cover_the_whole_tree(self):
        self.start_app('tree', '60')
        self.wait_for(lambda: (self.home/'child').exists())
        self.wait_for(lambda: (self.proc().get('mem_bytes') or 0) > 60 << 20, timeout=10)
        self.assertEqual(self.proc()['procs'], 2)
        info = self.describe()
        self.assertRegex(info['memory'], r'^\d+\.\d MiB for 2 processes \(first one \d+\.\d MiB\)$')
        self.assertRegex(self.cli('list'), r'\d+\.\d MB')
        child = int((self.home/'child').read_text())
        self.cli('stop', 'probe')
        self.assertFalse(Path(f'/proc/{child}').exists())

    def test_max_memory_restarts_after_three_samples(self):
        self.cli('start', sys.executable, '--name', 'probe', '--max-memory', '40M', '--',
                 '-u', str(self.app), 'tree', '80')
        self.wait_for(lambda: self.runs() >= 2, timeout=20)
        info = self.describe()
        self.assertIn('40M', info['max memory'])
        self.assertRegex(info['last restart'], r'^memory \d+\.\d MiB over max-memory 40M for 3 samples in a row · ')
        self.wait_for(lambda: '[pm3] restarted: memory' in self.log_text())
        self.cli('stop', 'probe')

    def test_stop_exit_codes_mean_done(self):
        self.cli('start', sys.executable, '--name', 'probe', '--stop-exit-codes', '0,2', '--no-wait', '--',
                 '-u', str(self.app), 'exit', '2', '0.3')
        self.wait_for(lambda: self.status() == 'stopped')
        time.sleep(1.5)
        self.assertEqual(self.runs(), 1)
        self.assertEqual(self.proc()['restarts'], 0)
        self.assertEqual(self.describe()['stop exit codes'], '0 2')
        self.cli('delete', 'probe')
        (self.home/'runs').unlink()
        # Any other code is a crash as before.
        self.cli('start', sys.executable, '--name', 'probe', '--stop-exit-codes', '2', '--no-wait', '--',
                 '-u', str(self.app), 'exit', '3', '0.3')
        self.wait_for(lambda: self.runs() >= 2)
        self.cli('delete', 'probe')

    def test_restart_delay_is_a_floor_under_the_backoff(self):
        self.cli('start', sys.executable, '--name', 'probe', '--restart-delay', '3s', '--no-wait', '--',
                 '-u', str(self.app), 'exit', '3', '1.5')
        self.wait_for(lambda: self.runs() == 1)
        first = time.monotonic()
        self.wait_for(lambda: self.runs() == 2, timeout=15)
        # 1.5 s of running, then 3 s of waiting.
        self.assertGreater(time.monotonic() - first, 4.2)
        self.assertIn('3000 ms before each restart', self.describe()['autorestart'])
        self.assertEqual(self.describe()['last exit'], '3')
        self.cli('delete', 'probe')

    def test_reset_zeroes_counters_and_starts_nothing(self):
        self.start_app()
        for n in (2, 3):
            os.kill(self.app_pid(), signal.SIGKILL)
            self.wait_for(lambda: self.runs() == n and self.status() == 'running')
        self.assertEqual(self.proc()['restarts'], 2)
        self.assertEqual(self.describe()['last exit'], 'killed by signal 9')
        pid = self.app_pid()
        self.assertIn('√ probe', self.cli('reset', 'probe'))
        self.assertEqual(self.proc()['restarts'], 0)
        self.assertEqual(self.app_pid(), pid)
        self.cli('stop', 'probe')
        self.cli('reset', 'all')
        time.sleep(1)
        self.assertEqual(self.status(), 'stopped')
        self.assertEqual(self.runs(), 3)
        self.assertNotEqual(self.run_cli('reset', 'nope').returncode, 0)

    def test_restart_reasons_are_logged(self):
        self.cli('start', sys.executable, '--name', 'probe', '--log-timestamps', '--',
                 '-u', str(self.app), 'say')
        self.wait_for(lambda: (self.home/'pid').exists())
        self.cli('restart', 'probe')
        self.wait_for(lambda: self.runs() == 2)
        os.kill(self.app_pid(), signal.SIGKILL)
        self.wait_for(lambda: self.runs() == 3)
        self.wait_for(lambda: 'killed by signal SIGKILL' in self.log_text())
        lines = self.log_text().splitlines()
        stamp = r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}([+-]\d\d:\d\d|Z) '
        for line in lines:
            self.assertRegex(line, '^' + stamp)
        text = '\n'.join(l.split(' ', 1)[1] for l in lines)
        self.assertIn('hello\nsecond line\n[pm3] restarted: pm3 restart\nhello', text)
        self.assertIn('[pm3] restarted: killed by signal SIGKILL (9)', text)
        self.assertIn('killed by signal SIGKILL (9)', self.describe()['last restart'])
        self.assertIn('yes', self.describe()['log timestamps'])

    def test_cron_restarts_running_processes_only(self):
        self.cli('start', sys.executable, '--name', 'probe', '--cron', '* * * * *', '--',
                 '-u', str(self.app), 'normal')
        self.cli('start', '/bin/sleep', '--name', 'idle', '--cron', '* * * * *', '--', '1000')
        self.cli('stop', 'idle')
        self.wait_for(lambda: (self.home/'pid').exists())
        self.assertRegex(self.describe()['cron'], r'^\* \* \* \* \* · next \d{4}-\d\d-\d\d \d\d:\d\d$')
        self.wait_for(lambda: self.runs() == 2, timeout=75)
        self.assertTrue(self.describe()['last restart'].startswith('cron "* * * * *" · '))
        self.assertEqual(self.proc()['restarts'], 1)
        self.assertEqual(self.proc('idle')['status'], 'stopped')
        bad = self.run_cli('start', '/bin/sleep', '--name', 'bad', '--cron', '0 25 * * *', '--', '1')
        self.assertNotEqual(bad.returncode, 0)
        self.assertIn('hour', bad.stderr)
        self.cli('delete', 'all', '--yes')

    def test_log_dir_holds_the_log_files(self):
        (self.home/'project').mkdir()
        self.cli('start', sys.executable, '--name', 'probe', '--cwd', 'project', '--log-dir', 'project/logs',
                 '--', '-u', str(self.app), 'say')
        logs = self.home/'project/logs'
        self.wait_for(lambda: 'second' in self.log_text(path=logs/'stdout.log'))
        self.assertEqual(self.describe()['stdout log'], str(logs/'stdout.log'))
        self.assertFalse((self.home/'.pm3/processes/probe/stdout.log').exists())
        self.cli('save')
        self.assertIn(f'log-dir "{logs}"', (self.home/'.pm3/configs/probe.kdl').read_text())
        taken = self.run_cli('start', '/bin/sleep', '--name', 'other', '--log-dir', 'project/logs', '--', '9')
        self.assertNotEqual(taken.returncode, 0)
        self.assertIn('log', taken.stdout + taken.stderr)
        self.assertIn('second line', self.cli('logs', 'probe', '--nostream'))

    def test_logs_since_and_grep_read_the_archives(self):
        self.cli('start', sys.executable, '--name', 'probe', '--max-size', '1', '--log-timestamps', '--',
                 '-u', str(self.app), 'spam')
        logs = self.home/'.pm3/processes/probe'
        self.wait_for(lambda: (logs/'stdout.1.log.gz').exists(), timeout=30)
        self.wait_for(lambda: not list(logs.glob('*.rotating')), timeout=30)
        self.wait_for(lambda: 'line 014999' in self.log_text(), timeout=30)
        found = self.cli('logs', 'probe', '--grep', 'line 000123 ')
        self.assertEqual(sum('line 000123 ' in l for l in found.splitlines()), 1, found)
        every = self.cli('logs', 'probe', '--grep', 'LINE 0', '-i', '--since', '1h', '--raw')
        self.assertEqual(sum(l.startswith('line ') or ' line ' in l for l in every.splitlines()), 15000)
        reply = json.loads(self.cli('logs', 'probe', '--grep', 'line 00001', '--json'))
        self.assertEqual(len(reply['matches']), 10)
        time.sleep(3)
        self.assertNotIn('line ', self.cli('logs', 'probe', '--since', '2s'))
        # Without timestamps --since goes by the time of each file.
        self.cli('start', sys.executable, '--name', 'plain', '--', '-u', str(self.app), 'say')
        self.wait_for(lambda: 'second' in self.log_text('plain'))
        rough = self.run_cli('logs', 'plain', '--since', '1h')
        self.assertEqual(rough.returncode, 0, rough.stderr)
        self.assertIn('second line', rough.stdout)
        self.assertIn('approximate', rough.stderr)

    def test_infra_files_of_0_5_apply_and_export_upgrades_them(self):
        project = self.project()
        self.write_infra(project, self.block('api', format=3))
        out = self.apply(project)
        self.assertEqual(out.returncode, 0, out.stdout + out.stderr)
        self.assertIn('format=3', out.stdout + out.stderr)
        self.assertIn('pm3 export', out.stdout + out.stderr)
        self.wait_runs(project, 'api', 1)
        self.cli('export', str(project/'infra.pm3.kdl'), '--only', 'api', '--force')
        text = (project/'infra.pm3.kdl').read_text()
        self.assertIn('process "api" format=4', text)
        for line in ('stop-exit-codes #null', 'max-memory #null', 'cron #null', 'log-timestamps #false',
                     'log-dir #null', 'delay-ms=0'):
            self.assertIn(line, text)
        self.assertEqual(self.changes(self.apply_json(project, '--dry-run')), {'api': 'unchanged'})
        # Format 4 insists on every new line.
        self.write_infra(project, self.block('api', cron=None))
        out = self.apply(project)
        self.assertEqual(out.returncode, 1)
        self.assertIn('cron', out.stderr)
        self.assertIn('line', out.stderr)

    def test_apply_sets_the_new_settings(self):
        project = self.project()
        self.write_infra(project, self.block('api', stop_exit_codes='0 2', max_memory='"500M"',
                                             cron='"0 3 * * *"', log_timestamps='#true', log_dir='"logs"',
                                             restart='autorestart=#true max-restarts=15 min-uptime-ms=1000 delay-ms=2000'))
        (project/'logs').mkdir()
        self.apply_json(project)
        self.wait_runs(project, 'api', 1)
        info = self.describe('api')
        self.assertEqual(info['stop exit codes'], '0 2')
        self.assertTrue(info['max memory'].startswith('500M'))
        self.assertTrue(info['cron'].startswith('0 3 * * * · next '))
        self.assertEqual(info['stdout log'], str(project/'logs/stdout.log'))
        self.assertEqual(self.changes(self.apply_json(project)), {'api': 'unchanged'})
        exported = self.cli('export', '-')
        self.assertIn('log-dir "./shop/logs"', exported)
        self.assertIn('max-memory "500M"', exported)


if __name__ == '__main__':
    unittest.main(argv=[sys.argv[0], *options.tests], verbosity=2)
