#!/usr/bin/env python3
"""End-to-end Linux process lifecycle checks against real CLI/daemon binaries:
argument passing, SIGTERM-then-SIGKILL stops, automatic restarts, save/restore,
stable ids, strict KDL configs and their migration, isolated per-process .env
files, per-process metrics files, log rotation and framing, the limits of the
CLI port, detailed errors and per-process results, and `pm3 import` from a
stand-in pm2."""
import argparse
import gzip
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
(home/'env.json').write_text(json.dumps({'greeting': os.environ.get('GREETING'), 'cwd': os.getcwd(),
                                         'leak': os.environ.get('LEAK_FROM_DAEMON'), 'keys': sorted(os.environ)}))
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


class Lifecycle(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='pm3-lifecycle-')
        self.home = Path(self.temp.name)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith('PM3_')}
        self.env['HOME'] = str(self.home)
        self.env['PM3_RESTORE'] = '1'  # as the systemd unit does: revive saved configs at boot
        self.env['LEAK_FROM_DAEMON'] = 'x'  # must not reach managed processes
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

    def proc(self, name='probe'):
        return next(p for p in json.loads(self.cli('list', '--json')) if p['name'] == name)

    def status(self):
        return self.proc()['status']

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
            key, _, value = line.strip().partition('  ')
            rows[key] = value.strip()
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
        self.assertIn(f'process "probe" format=2 id={probe_id} {{', (self.home/'.pm3/configs/probe.kdl').read_text())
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
        self.assertIn('process "probe" format=2 id=7 {', (configs/'probe.kdl').read_text())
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
        self.assertIn('process "probe" format=2 id=9 {', upgraded)
        self.assertIn('max-log-size-mb 10', upgraded)
        self.assertEqual(self.describe()['id'], '9')

    def test_delete_ends_log_readers_and_drops_metrics(self):
        self.start_app()
        metrics = self.home/'.pm3/processes/probe/metrics.pm3m'
        self.wait_for(lambda: metrics.exists())
        # A fixed-size columnar ring: 16-byte header + 24 h of (u32, u16, u32).
        self.assertEqual(metrics.stat().st_size, 16 + 86400 * 10)
        self.assertEqual(metrics.read_bytes()[:5], b'PM3M\x01')
        self.wait_for(lambda: len(self.cli('metrics', 'probe').strip().splitlines()) >= 2, timeout=10)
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
        self.assertIn('✔ probe', out.stdout)
        self.assertIn('stopped in', out.stdout)
        self.assertIn("✖ prob  no process named 'prob'", out.stdout)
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
        self.assertIn('✔ probe', self.cli('start', 'probe'))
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
        self.assertIn('✔ probe.kdl', self.cli('check'))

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
        self.assertIn('✔ probe', revived)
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
        self.assertIn('✔ web', text)
        self.assertIn('stopped in PM2', text)
        self.assertIn('✖ broken', text)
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


if __name__ == '__main__':
    unittest.main(argv=[sys.argv[0]], verbosity=2)
