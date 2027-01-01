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
# metrics.pm3m with the default tiers: header, 1s/24h (10 B a point), 1m/30d and 15m/400d (18 B).
DEFAULT_METRICS_FILE = 64 + 86400 * 10 + 43200 * 18 + 38400 * 18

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
    f.write(json.dumps({'pid': os.getpid(), 'args': sys.argv[2:], 'env': dict(os.environ), 't': time.time()}) + '\n')
if 'crash' in sys.argv: sys.exit('worker crashed on purpose')
if 'once' in sys.argv: sys.exit(0)
if 'slow' in sys.argv: signal.signal(signal.SIGTERM, lambda *_: (time.sleep(.3), sys.exit(0)))
while True: time.sleep(.05)
'''

# Answers /health with 200, or 503 while the file sick-PORT exists.
SERVER = r'''
import http.server, os, socket, sys, time
port = int(os.environ['PORT'])
with open(f'runs-srv-{port}', 'a') as f:
    f.write(f'{time.time()}\n')
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(503 if os.path.exists(f'sick-{port}') else 200)
        self.end_headers()
        self.wfile.write(b'ok')
    def log_message(self, *a): pass
http.server.HTTPServer(('127.0.0.1', port), H).serve_forever()
'''

# Says READY=1 on NOTIFY_SOCKET after a second, then waits.
NOTIFIER = r'''
import os, socket, time
time.sleep(1)
addr = os.environ['NOTIFY_SOCKET']
if addr.startswith('@'):
    addr = '\0' + addr[1:]
with open('ready-at', 'w') as f:
    f.write(str(time.time()))
socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM).sendto(b'READY=1', addr)
while True: time.sleep(1)
'''


def free_ports(count):
    """A base port with `count` free ports from it."""
    import random
    for _ in range(100):
        base = random.randint(20000, 40000)
        try:
            held = []
            for p in range(base, base + count):
                s = socket.socket()
                s.bind(('127.0.0.1', p))
                held.append(s)
            for s in held:
                s.close()
            return base
        except OSError:
            for s in held:
                s.close()
    raise RuntimeError('no free ports')


def resp(url, *command):
    """One command to valkey at a redis:// URL; the reply as text."""
    from urllib.parse import urlsplit
    u = urlsplit(url)
    s = socket.create_connection((u.hostname, u.port), timeout=10)
    f = s.makefile('rb')

    def send(*words):
        s.sendall(b''.join([f'*{len(words)}\r\n'.encode()]
                           + [f'${len(w.encode())}\r\n{w}\r\n'.encode() for w in words]))
        line = f.readline().decode().rstrip('\r\n')
        if line.startswith('$'):
            n = int(line[1:])
            return None if n < 0 else f.read(n + 2)[:-2].decode()
        if line.startswith('-'):
            raise RuntimeError(line)
        return line[1:]
    try:
        if u.password:
            send(*(['AUTH', u.username, u.password] if u.username else ['AUTH', u.password]))
        return send(*command)
    finally:
        s.close()


def needs_root(test):
    """Databases run as their own OS users: the daemon must be root."""
    return unittest.skipUnless(os.geteuid() == 0 and not os.environ.get('PM3_NO_DB_TESTS'),
                               'databases need a root daemon (set PM3_NO_DB_TESTS to skip)')(test)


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
        self.wait_for(lambda: (self.home/'.pm3/daemon.kdl').exists())
        self.wait_for(lambda: self.run_cli('ping').returncode == 0)

    def stop_daemon(self):
        self.daemon.send_signal(signal.SIGTERM)
        self.assertEqual(self.daemon.wait(timeout=25), 0, self.daemon_log())
        (self.home/'.pm3/daemon.kdl').unlink(missing_ok=True)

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
        return next(p for p in json.loads(self.cli('list', '--flat', '--json')) if p['name'] == name)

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
        self.assertRegex(table, r'│ ID │ NAME +│ TYPE +│ STATUS +│ RST │')
        self.assertRegex(self.cli('list', '--flat'), r'│ ID │ NAME +│ STATUS +│ RST │')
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
        # install.sh saves every service with `pm3 dump` and looks for this.
        self.assertRegex(self.cli('dump'), r'(configs|definitions) saved to')
        saved = (self.home/'.pm3/configs/probe.kdl').read_text()
        self.assertIn('process "probe"', saved)
        self.assertIn('active #true', saved)
        self.assertIn(f'run "{os.path.realpath(sys.executable)}" "-u" "{self.app}" "normal"', saved)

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
        text = (self.home/'.pm3/daemon.kdl').read_text()
        return int(next(l for l in text.splitlines() if l.startswith('port '))[5:])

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
        self.assertIn(f'process "probe" id={probe_id} {{', (self.home/'.pm3/configs/probe.kdl').read_text())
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

    def test_definitions_of_0_1_and_0_2_are_refused_with_a_hint(self):
        self.stop_daemon()
        configs = self.home/'.pm3/configs'
        configs.mkdir(parents=True, exist_ok=True)
        (configs/'probe.json').write_text(json.dumps({
            'proc_name': 'probe', 'id': 7, 'exec_dir': str(self.home), 'exec_name': sys.executable,
            'exec_args': ['-u', str(self.app), 'normal'], 'env': {'GREETING': 'from json'}, 'active': True}))
        check = self.run_cli('check')
        self.assertEqual(check.returncode, 1, check.stdout)
        self.assertIn('pm3 0.6.1', check.stdout)
        self.start_daemon()
        time.sleep(1)
        self.assertFalse((self.home/'env.json').exists())
        self.assertIn('pm3 0.6.1', self.daemon_log())
        self.assertTrue((configs/'probe.json').exists())

    def test_files_written_by_0_3_still_load_and_are_upgraded(self):
        self.stop_daemon()
        configs = self.home/'.pm3/configs'
        configs.mkdir(parents=True, exist_ok=True)
        # 0.3 left out `max-log-size-mb` at its default (and `args` when empty).
        (configs/'probe.kdl').write_text(
            f'process "probe" id=9 {{\n    exec "{sys.executable}"\n'
            f'    args "-u" "{self.app}" "normal"\n    cwd "{self.home}"\n    active #true\n'
            '    restart autorestart=#true max-restarts=15 min-uptime-ms=1000\n    kill-timeout-ms 5000\n}\n')
        self.assertIn('written by an older pm3', self.cli('check'))
        self.start_daemon()
        self.wait_for(lambda: (self.home/'pid').exists())
        upgraded = (configs/'probe.kdl').read_text()
        self.assertIn('process "probe" id=9 {', upgraded)
        self.assertIn('max-log-size "10M"', upgraded)
        self.assertEqual(self.describe()['id'], '9')

    def test_delete_ends_log_readers_and_drops_metrics(self):
        self.start_app()
        metrics = self.home/'.pm3/processes/probe/metrics.pm3m'
        self.wait_for(lambda: metrics.exists())
        # A fixed-size file of three tiers (version 2).
        self.assertEqual(metrics.stat().st_size, DEFAULT_METRICS_FILE)
        self.assertEqual(metrics.read_bytes()[:6], b'PM3M\x02\x03')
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
        for key in ('run', 'cwd', 'active', 'restart', 'kill-timeout', 'max-log-size'):
            self.assertIn(f'\n    {key} ', good)
        self.assertIn('√ probe.kdl', self.cli('check'))

        # A misspelled setting is an error, with the line and the right name.
        (configs/'probe.kdl').write_text(good.replace('kill-timeout ', 'kill-timout '))
        out = self.run_cli('revive')
        self.assertEqual(out.returncode, 1, out.stdout)
        self.assertIn('nothing was changed', out.stderr)
        self.assertIn("did you mean 'kill-timeout'", out.stderr)
        self.assertEqual(self.runs(), 1)  # still the first run
        self.assertEqual(self.status(), 'running')
        check = self.run_cli('check')
        self.assertEqual(check.returncode, 1)
        self.assertIn("did you mean 'kill-timeout'", check.stdout)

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
        self.assertIn('run "', plan)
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
        names = [p['name'] for p in json.loads(self.cli('list', '--flat', '--json'))]
        self.assertEqual(names, ['web'])
        self.assertIn('kill-timeout "3s"', (self.home/'.pm3/configs/web.kdl').read_text())
        env = (self.home/'.pm3/processes/web/.env').read_text()
        self.assertNotIn('PM2_HOME', env)

    # --- metrics history ---

    def v1_metrics(self, points):
        """A metrics file as pm3 0.3 to 0.8.0 wrote it: a day of seconds in three columns."""
        import struct
        ts, cpu, mem = bytearray(86400 * 4), bytearray(86400 * 2), bytearray(86400 * 4)
        for t, c, m in points:
            slot = t % 86400
            struct.pack_into('<I', ts, slot * 4, t)
            struct.pack_into('<H', cpu, slot * 2, c)
            struct.pack_into('<I', mem, slot * 4, m)
        return b'PM3M\x01\x00\x00\x00' + struct.pack('<II', 86400, 1) + bytes(ts) + bytes(cpu) + bytes(mem)

    def metrics_json(self, *args):
        return json.loads(self.cli('--json', 'metrics', *args))

    def test_metrics_of_0_8_0_and_of_other_tiers_are_rebuilt_without_loss(self):
        self.start_app()
        metrics = self.home/'.pm3/processes/probe/metrics.pm3m'
        self.wait_for(lambda: metrics.exists())
        self.cli('save')
        self.stop_daemon()
        # Two hours of 25.0% and 300 MiB, as 0.8.0 kept them, up to a minute before `now`.
        now = int(time.time()) // 900 * 900
        metrics.write_bytes(self.v1_metrics((t, 250, 300 << 10) for t in range(now - 7200, now - 60)))
        self.start_daemon()
        self.wait_for(lambda: metrics.read_bytes()[:6] == b'PM3M\x02\x03')
        self.assertEqual(metrics.stat().st_size, DEFAULT_METRICS_FILE)
        self.assertIn('metrics of probe: the 0.8.0 layout (1s/24h) -> 1s/24h, 1m/30d, 15m/400d',
                      self.daemon_log())
        planted = lambda p, step: now - 7200 <= p['ts'] < now - step  # noqa: E731
        minutes = [p for p in self.metrics_json('probe', '--since', '3h', '--step', '1m') if planted(p, 60)]
        self.assertEqual(len(minutes), 119)
        self.assertTrue(all(p['step'] == 60 and p['samples'] == 60 and p['cpu_percent'] == 25.0
                            and p['cpu_max_percent'] == 25.0 and p['mem_bytes'] == 300 << 20
                            for p in minutes), minutes[:3])
        seconds = self.metrics_json('probe', '--since', '3h', '--step', '1s')
        self.assertEqual(len([p for p in seconds if planted(p, 0)]), 7140)
        # Seconds for an hour and 5-minute points: rebuilt from what the file has.
        (self.home/'.pm3/pm3.kdl').write_text('metrics {\n    tier "1s" keep="1h"\n    tier "5m" keep="2d"\n}\n')
        self.stop_daemon()
        self.start_daemon()
        self.wait_for(lambda: metrics.stat().st_size == 64 + 3600 * 10 + 576 * 18)
        fives = [p for p in self.metrics_json('probe', '--since', '3h', '--step', '5m') if planted(p, 300)]
        self.assertEqual(len(fives), 23)
        self.assertTrue(all(p['step'] == 300 and p['samples'] == 300 and p['cpu_max_percent'] == 25.0
                            for p in fives), fives[:3])
        # A table over 30 days: points of 12 hours, with dates.
        table = self.cli('metrics', 'probe', '--since', '30d')
        self.assertIn('CPU MAX', table)
        self.assertRegex(table, r'│ \d\d-\d\d \d\d:\d\d +│')
        self.assertIn('points of 12h', table)

    def test_the_server_has_its_own_history(self):
        server = self.home/'.pm3/server/metrics.pm3m'
        self.wait_for(lambda: server.exists(), timeout=10)
        self.wait_for(lambda: len(self.metrics_json('--server', '--since', '30')) >= 2, timeout=10)
        last = self.metrics_json('--server', '--since', '30')[-1]
        self.assertGreater(last['mem_bytes'], 0)
        self.assertLessEqual(last['cpu_percent'], 100.0)
        self.assertIn('server, CPU of all cores', self.cli('metrics', '--server', '--since', '1h'))
        self.start_app()
        both = self.run_cli('metrics', 'probe', '--server')
        self.assertNotEqual(both.returncode, 0)
        bad = self.run_cli('metrics', 'probe', '--since', 'soon')
        self.assertNotEqual(bad.returncode, 0)
        self.assertIn('--since', bad.stderr + bad.stdout)

    def test_an_entity_keeps_its_own_tiers_and_a_change_does_not_restart_it(self):
        project = self.project()
        self.write_infra(project, 'project "shop"\n', self.block('api', metrics='{ tier "1s" keep="2h" }'))
        first = self.apply(project)
        self.assertEqual(first.returncode, 0, first.stdout + first.stderr)
        metrics = self.home/'.pm3/processes/api/metrics.pm3m'
        self.wait_for(lambda: metrics.exists() and metrics.stat().st_size == 64 + 7200 * 10)
        self.wait_for(lambda: self.proc('api')['pid'])
        pid = self.proc('api')['pid']
        self.write_infra(project, 'project "shop"\n',
                         self.block('api', metrics='{ tier "1s" keep="3h"; tier "1h" keep="30d" }'))
        plan = self.apply(project)
        self.assertEqual(plan.returncode, 0, plan.stdout + plan.stderr)
        self.assertIn('not restarted', plan.stdout)
        self.assertIn('metrics file', plan.stdout)
        self.wait_for(lambda: metrics.stat().st_size == 64 + 10800 * 10 + 720 * 18)
        self.assertEqual(self.proc('api')['pid'], pid)
        self.assertIn('metrics { tier "1s" keep="3h"; tier "1h" keep="30d" }',
                      (self.home/'.pm3/configs/api.kdl').read_text())
        # The rules are checked like any other setting.
        self.write_infra(project, 'project "shop"\n', self.block('api', metrics='{ tier "1m" keep="90s" }'))
        bad = self.run_cli('check', str(project/'infra.pm3.kdl'))
        self.assertNotEqual(bad.returncode, 0)
        self.assertIn('whole number of steps', bad.stdout + bad.stderr)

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

    def block(self, name, args='', kind='process', **settings):
        """An entity of a project file, in the current minimal form."""
        lines = {'run': f'"{sys.executable}" "-u" "worker.py" "{name}" {args}'.rstrip(), 'env-file': '".env"'}
        lines.update({k.replace('_', '-'): v for k, v in settings.items()})
        return (f'{kind} "{name}" {{\n'
                + ''.join(f'    {k} {v}\n' for k, v in lines.items() if v is not None) + '}\n')

    def old_block(self, name, args='', format=4, **settings):
        """A block as pm3 0.5 (format=3) and 0.6.1 (format=4) wrote them."""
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
        return self.run_cli('up', str(project/'infra.pm3.kdl'), *args)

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
        return [(p['id'], p['name'], p['pid']) for p in json.loads(self.cli('list', '--flat', '--json'))], files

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
        here = subprocess.run([CLI, 'up'], env=self.env, cwd=project, text=True, capture_output=True, timeout=30)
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
        self.write_infra(project, self.block('api', kill_timeout='"1234ms"'))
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
        self.write_infra(project, self.block('api', '"--port" "3000"', kill_timeout='"7s"'), self.block('web'))
        out = self.apply(project)
        self.assertEqual(out.returncode, 0, out.stdout+out.stderr)
        self.assertRegex(out.stdout, r'~ │ api \(\d+\) +│ changed, restarts')
        self.assertRegex(out.stdout, r'│ +run +"')
        self.assertRegex(out.stdout, r'"api"[\s│]*"--port" "3000"')
        self.assertRegex(out.stdout, r'kill-timeout +"5s" → "7s"')
        self.assertRegex(out.stdout, r'= │ web \(\d+\) +│ unchanged')
        self.assertEqual(self.wait_runs(project, 'api', 2)['args'], ['--port', '3000'])
        self.assertEqual((self.proc('web')['pid'], self.proc('api')['id']), (web['pid'], api_id))
        self.assertIn('kill-timeout "7s"', (self.home/'.pm3/configs/api.kdl').read_text())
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
                         self.block('api', kill_timout='"1s"'),
                         self.block('new', cwd='"nowhere"', env_file='".env.missing"'),
                         self.block('fine'))
        for args in ([], ['--dry-run'], ['--prune']):
            out = self.apply(project, *args)
            self.assertEqual(out.returncode, 1)
            self.assertIn("(3 problems); nothing was changed", out.stderr)
            self.assertIn('line 4 ', out.stderr)
            self.assertIn("did you mean 'kill-timeout'", out.stderr)
            self.assertIn("new: 'cwd' is not a directory", out.stderr)
            self.assertIn('.env.missing does not exist', out.stderr)
        self.assertEqual(len(json.loads(self.apply(project, '--json').stdout)['error']['details']), 3)
        check = self.run_cli('check', str(project/'infra.pm3.kdl'))
        self.assertEqual(check.returncode, 1, check.stdout)
        whole = self.block('api')
        (project/'infra.pm3.kdl').write_text(whole[:len(whole)//2])
        self.assertEqual(self.apply(project).returncode, 1)
        self.assertEqual(self.state(), before)
        self.assertEqual(self.run_cli('up', 'nothing-here.kdl').returncode, 1)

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
        names = [p['name'] for p in json.loads(self.cli('list', '--flat', '--json'))]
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
        self.assertIn('2 names are already taken; nothing was changed', out.stderr)
        self.assertIn('it was started by hand', out.stderr)
        self.assertIn(f'it belongs to project blog ({blog}/infra.pm3.kdl)', out.stderr)
        self.assertIn('pm3 up --adopt', out.stderr)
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
        self.assertEqual({p['name']: p['id'] for p in json.loads(self.cli('list', '--flat', '--json'))}, ids)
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
        self.write_infra(project, self.block('bad', '"crash"', max_restarts='0'),
                         self.block('once', '"once"', restart='"never"', min_uptime='"0s"'), self.block('api'))
        out = self.apply(project)
        self.assertEqual(out.returncode, 1, out.stdout)
        self.assertIn('× bad', out.stdout)
        self.assertIn('worker crashed on purpose', out.stdout)
        self.assertIn('√ once', out.stdout)  # ran to its end, as it should
        self.assertIn('√ api', out.stdout)
        # Not running is not "nothing to do"; a finished job is.
        reply = self.apply_json(project)
        self.assertFalse(reply['ok'])
        self.assertEqual([r['name'] for r in reply['results']], ['bad'])
        self.assertEqual(len(self.worker_runs(project, 'bad')), 2)
        self.assertEqual(len(self.worker_runs(project, 'once')), 1)

    def test_apply_changes_nothing_when_a_file_cannot_be_written(self):
        project = self.project()
        self.write_infra(project, self.block('api'), self.block('web'))
        self.apply_json(project)
        before = self.state()
        self.write_infra(project, self.block('api', kill_timeout='"1ms"'), self.block('web', kill_timeout='"1ms"'),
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
        both = [subprocess.Popen([CLI, 'up', str(project/'infra.pm3.kdl'), '--restart', '--no-wait'], env=self.env,
                                 cwd=self.home, stdout=subprocess.DEVNULL) for _ in range(4)]
        self.assertEqual([p.wait(timeout=30) for p in both], [0]*4)
        pid = self.proc('api')['pid']
        self.wait_for(lambda: pid in [r['pid'] for r in self.worker_runs(project, 'api')])
        time.sleep(.5)  # a second copy would have written its line by now
        alive = [r['pid'] for r in self.worker_runs(project, 'api') if Path(f"/proc/{r['pid']}").exists()]
        self.assertEqual(alive, [pid])

    def test_saved_files_of_0_4_to_0_6_load_and_are_rewritten(self):
        self.start_app()
        self.cli('save')
        saved = self.home/'.pm3/configs/probe.kdl'
        now = saved.read_text()
        self.assertNotIn('format=', now)
        id_ = self.proc()['id']
        old4 = (f'process "probe" format=4 id={id_} {{\n    exec "{os.path.realpath(sys.executable)}"\n'
                f'    args "-u" "{self.app}" "normal"\n    cwd "{self.home}"\n    active #true\n'
                '    restart autorestart=#true max-restarts=15 min-uptime-ms=1000 delay-ms=0\n'
                '    stop-exit-codes #null\n    kill-timeout-ms 5000\n    max-memory #null\n    cron #null\n'
                '    max-log-size-mb 10\n    log-timestamps #false\n    log-dir #null\n    env-file #null\n'
                '    infra-file #null\n}\n')
        old3 = old4.replace('format=4', 'format=3').replace(' delay-ms=0', '')
        old3 = ''.join(l for l in old3.splitlines(True) if not l.strip().startswith(
            ('stop-exit-codes', 'max-memory', 'cron', 'log-timestamps', 'log-dir')))
        for old in (old4, old3):
            with self.subTest(old=old[:30]):
                self.stop_daemon()
                saved.write_text(old)
                self.assertIn('√ probe.kdl', self.cli('check'))
                self.start_daemon()
                self.wait_for(lambda: self.proc()['status'] == 'running')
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
        self.assertNotIn('cwd', text)  # the project's directory: the default
        self.assertRegex(text, r'run "python3[.\d]* -u \./worker\.py api"')
        self.assertIn('env-file "./.env.api"', text)
        self.assertEqual(text.count('env-file'), 1)  # 'other' has only what every process gets
        self.assertIn('project "shop"', text)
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
        self.assertIn('./worker.py api"', file.read_text())
        self.assertEqual((project/'.env.api').read_text().splitlines()[1:], ['TOKEN=pm2-secret'])
        self.assertEqual(json.loads(self.cli('list', '--flat', '--json')), [])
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

    def test_project_files_of_0_5_and_0_6_are_brought_up_and_rewritten(self):
        project = self.project()
        file = project/'infra.pm3.kdl'
        old = self.old_block('api', format=3) + self.old_block('web', format=4)
        file.write_text(old)
        dry = self.apply(project, '--dry-run')
        self.assertEqual(dry.returncode, 0, dry.stdout + dry.stderr)
        self.assertIn('written for pm3 0.5 to 0.6.1', dry.stdout)
        self.assertEqual(file.read_text(), old)
        out = self.apply(project)
        self.assertEqual(out.returncode, 0, out.stdout + out.stderr)
        self.assertIn('rewrote', out.stdout)
        self.wait_runs(project, 'api', 1)
        text = file.read_text()
        self.assertNotIn('format=', text)
        self.assertIn('process "web" {', text)
        self.assertEqual((project/'infra.pm3.kdl.old').read_text(), old)
        self.assertEqual(self.changes(self.apply_json(project, '--dry-run')), {'api': 'unchanged', 'web': 'unchanged'})

    def test_apply_sets_the_new_settings(self):
        project = self.project()
        self.write_infra(project, self.block('api', stop_exit_codes='0 2', max_memory='"500M"',
                                             cron='"0 3 * * *"', log_timestamps='#true', log_dir='"logs"',
                                             restart_delay='"2s"'))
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


    # --- 0.7: projects, clusters ------------------------------------------

    def test_cluster_instances_get_their_ports_and_addresses(self):
        project = self.project()
        self.write_infra(project, 'project "shop"\n', self.block('web', kind='cluster', instances='3', port='4100'))
        self.apply_json(project)
        self.wait_for(lambda: len(self.worker_runs(project, 'web')) >= 3)
        runs = self.worker_runs(project, 'web')
        seen = sorted((r['env']['PM3_INSTANCE'], r['env']['PORT'], r['env']['PM3_INSTANCE_PORT']) for r in runs)
        self.assertEqual(seen, [('0', '4100', '4100'), ('1', '4101', '4101'), ('2', '4102', '4102')])
        self.assertTrue(all(r['env']['PM3_INSTANCES'] == '3' for r in runs))
        copies = [p for p in json.loads(self.cli('list', '--flat', '--json')) if p['name'] == 'web']
        self.assertEqual([c['instance'] for c in copies], [0, 1, 2])
        id_ = copies[0]['id']
        self.assertEqual({c['id'] for c in copies}, {id_})
        tree = self.cli('ls')
        self.assertIn('3/3 running', tree)
        self.assertIn(f'{id_}:2', tree)
        self.assertIn('4100-4102', tree)
        # One instance by name:k or id:k; the whole cluster by its name.
        self.cli('stop', 'web:1')
        states = {c['instance']: c['status'] for c in json.loads(self.cli('list', '--flat', '--json')) if c['name'] == 'web'}
        self.assertEqual(states, {0: 'running', 1: 'stopped', 2: 'running'})
        self.cli('start', f'{id_}:1')
        out = self.run_cli('delete', 'web:1')
        self.assertEqual(out.returncode, 1)
        self.assertIn('pm3 scale web -1', out.stdout + out.stderr)
        out = self.run_cli('stop', 'web:7')
        self.assertIn('web has no instance 7', out.stdout + out.stderr)
        # Scaling: the new instance gets the next port; the file still says 3.
        self.cli('scale', 'web', '+1')
        self.wait_for(lambda: any(r['env']['PM3_INSTANCE'] == '3' for r in self.worker_runs(project, 'web')))
        self.assertEqual(next(r for r in self.worker_runs(project, 'web') if r['env']['PM3_INSTANCE'] == '3')['env']['PORT'], '4103')
        self.assertIn('4/3*', self.cli('ls'))
        reply = self.apply_json(project, '--dry-run')
        self.assertEqual(reply['plan'][0]['settings'][0]['setting'], 'instances')
        before = {c['instance']: c['pid'] for c in json.loads(self.cli('list', '--flat', '--json')) if c['name'] == 'web'}
        self.apply_json(project)
        after = {c['instance']: c['pid'] for c in json.loads(self.cli('list', '--flat', '--json')) if c['name'] == 'web'}
        self.assertEqual(after, {k: before[k] for k in (0, 1, 2)})  # going back to 3 restarts none
        # A rolling reload: one at a time, every pid new.
        self.cli('reload', 'web')
        again = {c['instance']: c['pid'] for c in json.loads(self.cli('list', '--flat', '--json')) if c['name'] == 'web'}
        self.assertTrue(all(again[k] != after[k] for k in after), (after, again))

    def test_projects_start_in_dependency_order_and_come_down(self):
        project = self.project()
        self.write_infra(project, 'project "shop"\n',
                         self.block('api', depends_on='"db"'),
                         self.block('db', min_uptime='"1s"'))
        self.apply_json(project)
        api = self.wait_runs(project, 'api', 1)
        db = self.worker_runs(project, 'db')[0]
        self.assertGreaterEqual(api['t'] - db['t'], 0.9)  # db was up for its min-uptime first
        self.assertIn('shop', self.cli('ls', '--projects'))
        self.assertEqual({p['name'] for p in json.loads(self.cli('ls', '@shop', '--json'))['projects'][0]['entities']}, {'api', 'db'})
        self.assertIn('db', self.cli('ls', 'shop/db'))
        # From the project's directory, without naming it.
        down = subprocess.run([CLI, 'down'], env=self.env, cwd=project, text=True, capture_output=True, timeout=30)
        self.assertEqual(down.returncode, 0, down.stdout + down.stderr)
        self.assertEqual({self.proc('api')['status'], self.proc('db')['status']}, {'stopped'})
        # Down stays down after a restart of the daemon.
        self.stop_daemon()
        self.start_daemon()
        time.sleep(1)
        self.assertEqual({self.proc('api')['status'], self.proc('db')['status']}, {'stopped'})
        self.apply_json(project)
        self.wait_runs(project, 'api', 2)
        self.assertTrue((self.home/'.pm3/projects/shop.kdl').exists())
        self.cli('down', 'shop', '--delete')
        self.assertEqual(json.loads(self.cli('list', '--flat', '--json')), [])
        self.assertFalse((self.home/'.pm3/projects/shop.kdl').exists())
        out = self.run_cli('down', 'nope')
        self.assertIn("no project named 'nope'", out.stdout + out.stderr)

    def test_a_port_in_use_is_named_before_the_start(self):
        held = socket.socket()
        held.bind(('127.0.0.1', 0))
        held.listen()
        port = held.getsockname()[1]
        self.addCleanup(held.close)
        out = self.run_cli('start', '--port', str(port), sys.executable, '--name', 'web', '--', '-u', str(self.app))
        self.assertEqual(out.returncode, 1, out.stdout)
        self.assertIn(f'port {port} is already in use', out.stdout + out.stderr)
        self.assertIn('python', out.stdout + out.stderr)  # its owner, from /proc

    def test_check_effective_and_minimal_export(self):
        project = self.project()
        self.write_infra(project, self.block('api'))
        eff = subprocess.run([CLI, 'check', '--effective'], env=self.env, cwd=project, text=True, capture_output=True, timeout=30)
        self.assertEqual(eff.returncode, 0, eff.stderr)
        for line in ('kill-timeout "5s"', 'max-restarts 15', 'restart "always"'):
            self.assertIn(line, eff.stdout)
        self.assertNotIn('dev-secret', eff.stdout)
        self.apply_json(project)
        full = self.cli('export', '-', '--full')
        self.assertIn('kill-timeout "5s"', full)
        self.assertNotIn('kill-timeout', self.cli('export', '-'))

    # --- 0.7: jobs and the scheduler ---------------------------------------

    def job(self, project, name, command, **settings):
        lines = {'run': json.dumps(command)}
        lines.update({k.replace('_', '-'): v for k, v in settings.items()})
        return (f'job "{name}" {{\n'
                + ''.join(f'    {k} {v}\n' for k, v in lines.items()) + '}\n')

    def history(self, name):
        return json.loads(self.cli('job', 'history', name, '--json'))['runs']

    def test_jobs_run_on_their_schedule_and_keep_a_history(self):
        project = self.project()
        self.write_infra(project, 'project "shop"\n',
                         self.job(project, 'tick', 'sh -c "echo tick $PM3_JOB_RUN"', schedule='"* * * * * *"'))
        self.apply_json(project)
        self.wait_for(lambda: len([r for r in self.history('tick') if r['result'] == 'succeeded']) >= 3, timeout=10)
        runs = self.history('tick')
        self.assertTrue(all(r['trigger'] == 'schedule' and r['code'] == 0 for r in runs[:3]), runs)
        # The end is noticed when the command exits, not at the next tick.
        self.assertTrue(all(r['end'] - r['start'] < 300 for r in runs[:3]), runs)
        # Each run on its second: the delay from the planned time is small.
        delays = [r['start'] - r['due'] for r in runs if r.get('due')]
        self.assertTrue(all(0 <= d < 200 for d in delays), delays)
        out = self.cli('logs', 'tick', '--run', 'last', '--raw')
        n = [r for r in runs if r['result'] == 'succeeded'][-1]['run']
        self.assertIn(f'[pm3] ── run #{n} ·', self.cli('logs', 'tick', '--run', str(n), '--raw'))
        self.assertIn('tick', out)
        log = self.log_text('tick')
        self.assertIn('\n' * 6 + '[pm3] ── run #', log)  # five blank lines
        self.assertRegex(log, r'\[pm3\] ── run #\d+ succeeded · \d+ms · exit 0 ──')
        tree = self.cli('ls')
        self.assertIn('job', tree)
        self.assertRegex(tree, r'ok \d\d:\d\d')
        self.assertIn('next', tree)
        # Stopped: the schedule stops too.
        self.cli('stop', 'tick')
        time.sleep(.3)
        count = len(self.history('tick'))
        time.sleep(2.2)
        self.assertEqual(len(self.history('tick')), count)
        self.assertIn('not scheduled', self.cli('job', 'history', 'tick'))
        # By hand, even while stopped.
        reply = json.loads(self.cli('job', 'run', 'tick', '--json'))
        self.wait_for(lambda: self.history('tick')[-1]['result'] == 'succeeded')
        self.assertEqual(self.history('tick')[-1]['run'], reply['run'])
        self.assertEqual(self.history('tick')[-1]['trigger'], 'pm3 job run')
        self.assertTrue((self.home/'.pm3/jobs/tick/runs.kdl').exists())

    def test_depends_on_a_job_runs_it_first_and_waits_for_success(self):
        project = self.project()
        def infra(command, api_args=''):
            self.write_infra(project, 'project "shop"\n',
                             self.job(project, 'migrate', command, schedule='"@daily"', retries='1', retry_delay='"100ms"'),
                             self.block('api', api_args, depends_on='"migrate"'))
        infra('sh -c "sleep 1; echo run >> migrated"')
        reply = self.apply_json(project)
        api = self.wait_runs(project, 'api', 1)
        runs = self.history('migrate')
        self.assertEqual([(r['trigger'], r['result']) for r in runs], [('depends-on', 'succeeded')])
        self.assertGreaterEqual(api['t'] * 1000, runs[0]['end'] - 50)  # api only after the run ended
        notes = {r['target']: r.get('note') or '' for r in reply['results']}
        self.assertIn('ran first: run #1 succeeded', notes['migrate'])
        # Nothing starts: the job does not run.
        self.apply_json(project)
        self.assertEqual(len(self.history('migrate')), 1)
        # api restarts: the job runs again first.
        infra('sh -c "sleep 1; echo run >> migrated"', 'v2')
        self.apply_json(project)
        self.wait_runs(project, 'api', 2)
        self.assertEqual((project/'migrated').read_text(), 'run\nrun\n')
        pid = self.proc('api')['pid']
        # The job fails, its retry too: api is not restarted and keeps running.
        infra('sh -c "exit 4"', 'v3')
        reply = self.apply_json(project)
        self.assertFalse(reply['ok'])
        api_result = next(r for r in reply['results'] if r['target'] == 'api')
        self.assertIn('job migrate, which it depends on, failed: run #4 failed (exit 4)', json.dumps(api_result))
        self.assertEqual([r['trigger'] for r in self.history('migrate')[-2:]], ['depends-on', 'retry 1'])
        self.assertEqual(self.proc('api')['pid'], pid)
        self.assertEqual(self.proc('api')['status'], 'running')
        # At daemon start the job runs before api too.
        infra('sh -c "echo run >> migrated"', 'v4')
        self.apply_json(project)
        self.wait_runs(project, 'api', 3)
        count = len(self.history('migrate'))
        self.stop_daemon()
        self.start_daemon()
        self.wait_runs(project, 'api', 4)
        self.assertEqual(len(self.history('migrate')), count + 1)
        self.assertEqual(self.history('migrate')[-1]['trigger'], 'depends-on')

    def test_job_retries_timeouts_concurrency_and_cancel(self):
        project = self.project()
        self.write_infra(project, 'project "shop"\n',
                         self.job(project, 'flaky', 'sh -c "exit 3"', schedule='"@daily"', retries='2', retry_delay='"100ms"'),
                         self.job(project, 'slow', 'sleep 30', schedule='"@daily"', timeout='"500ms"'),
                         self.job(project, 'long', 'sleep 30', schedule='"@daily"'))
        self.apply_json(project)
        self.cli('job', 'run', 'flaky')
        self.wait_for(lambda: [r['result'] for r in self.history('flaky')] == ['failed'] * 3, timeout=10)
        runs = self.history('flaky')
        self.assertEqual([r['trigger'] for r in runs], ['pm3 job run', 'retry 1', 'retry 2'])
        self.assertEqual({(r['result'], r['code']) for r in runs}, {('failed', 3)})
        time.sleep(.5)
        self.assertEqual(len(self.history('flaky')), 3)
        self.assertIn('failed', self.cli('ls'))

        self.cli('job', 'run', 'slow')
        self.wait_for(lambda: self.history('slow')[-1]['result'] == 'timeout', timeout=10)

        self.cli('job', 'run', 'long')
        self.wait_for(lambda: self.proc('long')['status'] == 'running')
        again = self.run_cli('job', 'run', 'long')
        self.assertEqual(again.returncode, 1)
        self.assertIn('concurrency forbid', again.stdout + again.stderr)
        self.assertEqual(self.history('long')[-1]['result'], 'skipped')
        self.cli('job', 'cancel', 'long')
        self.wait_for(lambda: self.history('long')[-2]['result'] == 'cancelled'
                      if len(self.history('long')) > 1 else False)
        self.assertEqual(self.run_cli('job', 'cancel', 'long').returncode, 1)
        self.assertEqual(self.run_cli('job', 'run', 'api').returncode, 1)

    def test_scheduler_is_accurate(self):
        """100 runs of a job every second: the delay from the planned time to
        the start (median ≤ 5 ms, p99 ≤ 20 ms), and to the first line the
        command itself writes (reported, not checked: it includes fork/exec)."""
        project = self.project()
        self.write_infra(project, 'project "shop"\n',
                         self.job(project, 'tick', 'sh -c "echo $PM3_JOB_RUN $(date +%s%N) >> stamps"',
                                  schedule='"* * * * * *"', keep_runs='200'))
        self.apply_json(project)
        self.wait_for(lambda: len([r for r in self.history('tick') if r['result'] == 'succeeded']) >= 101,
                      timeout=130)
        self.cli('stop', 'tick')
        runs = [r for r in self.history('tick') if r['trigger'] == 'schedule' and r.get('due')][1:101]
        delays = sorted(r['start'] - r['due'] for r in runs)
        seen = {}
        for line in (project/'stamps').read_text().split('\n'):
            if line.strip():
                n, ns = line.split()
                seen[int(n)] = int(ns) / 1e6
        child = sorted(seen[r['run']] - r['due'] for r in runs if r['run'] in seen)
        pick = lambda xs, q: xs[min(len(xs) - 1, int(q * len(xs)))]
        print(f'\nscheduler: {len(delays)} runs, start - due: median {pick(delays, .5)} ms, '
              f'p99 {pick(delays, .99)} ms, max {delays[-1]} ms; '
              f'first line of the command: median {pick(child, .5):.1f} ms, p99 {pick(child, .99):.1f} ms',
              file=sys.stderr)
        self.assertEqual(len(delays), 100)
        self.assertTrue(all(d >= 0 for d in delays), delays)
        self.assertLessEqual(pick(delays, .5), 5, delays)
        self.assertLessEqual(pick(delays, .99), 20, delays)

    # --- 0.7: health checks -------------------------------------------------

    def test_health_checks_show_and_restart_the_unhealthy_instance(self):
        project = self.project()
        (project/'srv.py').write_text(SERVER)
        base = free_ports(2)
        self.write_infra(project, 'project "shop"\n',
                         f'cluster "web" {{\n    run "{sys.executable} -u srv.py"\n    instances 2\n    port {base}\n'
                         '    health "http://127.0.0.1:{port}/health" {\n        interval "300ms"\n        retries 2\n'
                         '        start-interval "100ms"\n    }\n}\n')
        self.apply_json(project)
        copies = lambda: [p for p in json.loads(self.cli('list', '--flat', '--json')) if p['name'] == 'web']
        self.wait_for(lambda: [c['health'] for c in copies()] == ['healthy', 'healthy'], timeout=15)
        self.assertIn('2/2 healthy', self.cli('ls'))
        (project/f'sick-{base + 1}').write_text('')
        self.wait_for(lambda: copies()[1]['restarts'] >= 1, timeout=15)
        (project/f'sick-{base + 1}').unlink()
        info = json.loads(self.cli('describe', 'web:1', '--json'))
        self.assertIn('unhealthy: GET /health → 503 ×2', json.dumps(info, ensure_ascii=False))
        self.wait_for(lambda: [c['health'] for c in copies()] == ['healthy', 'healthy'], timeout=15)
        self.assertEqual(copies()[0]['restarts'], 0)

    def test_notify_readiness_orders_dependents(self):
        project = self.project()
        (project/'notifier.py').write_text(NOTIFIER)
        self.write_infra(project, 'project "shop"\n',
                         self.block('api', depends_on='"db"'),
                         f'process "db" {{\n    run "{sys.executable} -u notifier.py"\n    health "notify" {{\n'
                         '        start-interval "100ms"\n    }\n}\n')
        self.apply_json(project)
        api = self.wait_runs(project, 'api', 1)
        ready = float((project/'ready-at').read_text())
        self.assertGreaterEqual(api['t'], ready)
        self.assertEqual(self.proc('db')['health'], 'healthy')


    # Databases. Engines come from /var/lib/pm3/engines (downloaded once).

    def db_cleanup(self, project_name, *entities):
        import hashlib, shutil
        def clean():
            home = str(self.home/'.pm3')
            base = Path('/var/lib/pm3/instances')/hashlib.sha256(home.encode()).hexdigest()[:12]
            shutil.rmtree(base, ignore_errors=True)
            for e in entities:
                subprocess.run(['userdel', f'pm3-{project_name}-{e}'], capture_output=True)
        # Runs after delete all (cleanups run last first).
        self.addCleanup(clean)

    def ls_entity(self, name):
        tree = json.loads(self.cli('--json', 'ls'))
        return next(e for p in tree['projects'] for e in p['entities'] if e['name'] == name)

    @needs_root
    def test_sqlite_is_given_to_its_users_backed_up_and_restored(self):
        import sqlite3
        self.db_cleanup('lclite')
        project = self.project('lite')
        self.write_infra(project, 'project "lclite"\n',
                         'database "lite" {\n    engine "sqlite"\n    file "data/app.db"\n    backup "0 3 * * *"\n}\n',
                         self.block('api', uses='"lite"'))
        self.apply_json(project)
        api = self.wait_runs(project, 'api', 1)
        self.assertIn('app.db', api['env']['DATABASE_URL'])
        db = project/'data/app.db'
        con = sqlite3.connect(db)
        con.execute('CREATE TABLE t(v)')
        con.execute("INSERT INTO t VALUES ('before')")
        con.commit()
        con.close()
        self.assertIn('lite', self.cli('db', 'backup', 'lite'))
        row = self.ls_entity('lite')['backups'][0]
        self.assertEqual((row['block'], row['last_run']['result']), ('backup', 'ok'))
        self.assertIsNotNone(row['next_run'])
        con = sqlite3.connect(db)
        con.execute("UPDATE t SET v = 'after'")
        con.commit()
        con.close()
        self.cli('db', 'restore', 'lite', '--yes')
        con = sqlite3.connect(db)
        self.assertEqual(con.execute('SELECT v FROM t').fetchall(), [('before',)])
        con.close()
        info = json.loads(self.cli('describe', 'lite', '--json'))['database']
        self.assertEqual(info['used_by'][0]['name'], 'api')
        self.assertIn('DATABASE_URL', info['used_by'][0]['vars'])

    @needs_root
    def test_valkey_keeps_its_data_through_a_major_upgrade(self):
        self.db_cleanup('lcvk', 'kv')
        project = self.project('vk')
        self.write_infra(project, 'project "lcvk"\n',
                         'database "kv" {\n    engine "valkey 8"\n}\n',
                         self.block('api', uses='"kv"'))
        self.apply_json(project)
        api = self.wait_runs(project, 'api', 1)
        self.assertTrue(api['env']['REDIS_URL'].startswith('redis'))
        url = json.loads(self.cli('--json', 'db', 'url', 'kv', '--reveal'))['url']
        self.wait_for(lambda: self.proc('kv')['health'] == 'healthy', timeout=30)
        # The app's user may not SAVE; valkey writes its data when it stops.
        resp(url, 'SET', 'k', 'kept')
        infra = project/'infra.pm3.kdl'
        infra.write_text(infra.read_text().replace('valkey 8', 'valkey 9'))
        self.apply_json(project)
        # Another major version in the file: it runs what its data is, and says so.
        self.wait_for(lambda: self.proc('kv')['health'] == 'healthy', timeout=30)
        self.assertIn('pm3 db upgrade kv --to 9', self.cli('ls'))
        self.assertEqual(resp(url, 'GET', 'k'), 'kept')
        no_backup = self.run_cli('db', 'upgrade', 'kv', '--to', '9')
        self.assertNotEqual(no_backup.returncode, 0)
        self.assertIn('--yes', no_backup.stdout + no_backup.stderr)
        out = self.cli('db', 'upgrade', 'kv', '--to', '9', '--yes')
        self.assertRegex(out, r'valkey 8\.[\d.]+ → 9\.')
        self.assertEqual(resp(url, 'GET', 'k'), 'kept')
        self.assertNotIn('db upgrade kv --to', self.cli('ls'))
        self.assertIn('removed', self.cli('db', 'upgrade', 'kv', '--finish'))

    def psql(self, url, sql):
        """psql of the build the database runs on, as the app."""
        build = Path('/var/lib/pm3/engines')/json.loads(self.cli('describe', 'db', '--json'))['database']['build']
        psql = next(p for p in build.rglob('psql') if p.is_file())
        libs = ':'.join(str(d) for d in build.rglob('x86_64-linux-gnu') if d.is_dir())
        out = subprocess.run([str(psql), url, '-tAc', sql], capture_output=True, text=True, timeout=30,
                             env={'LD_LIBRARY_PATH': libs, 'PATH': '/usr/bin:/bin'})
        self.assertEqual(out.returncode, 0, out.stderr)
        return out.stdout.strip()

    @needs_root
    def test_postgres_takes_a_dump_and_comes_back_from_a_backup(self):
        self.db_cleanup('lcpg', 'db')
        project = self.project('pg')
        self.write_infra(project, 'project "lcpg"\n',
                         'database "db" {\n    engine "postgres 18"\n    backup "0 3 * * *"\n}\n',
                         self.block('api', uses='"db"'))
        self.apply_json(project)
        api = self.wait_runs(project, 'api', 1)
        for var in ('DATABASE_URL', 'PGHOST', 'PGPORT', 'PGUSER', 'PGPASSWORD', 'PGDATABASE'):
            self.assertIn(var, api['env'])
        (project/'dump.sql').write_text(
            'CREATE TABLE t(v text);\nINSERT INTO t SELECT g::text FROM generate_series(1, 500) g;\n')
        self.cli('db', 'import', 'db', '--from-file', str(project/'dump.sql'), '--yes')
        url = api['env']['DATABASE_URL']
        # Handed to the app's role: it may change what it got.
        self.assertEqual(self.psql(url, 'SELECT count(*) FROM t'), '500')
        self.cli('db', 'backup', 'db')
        self.psql(url, 'DELETE FROM t')
        self.cli('db', 'restore', 'db', '--yes')
        self.assertEqual(self.psql(url, 'SELECT count(*) FROM t'), '500')
        info = json.loads(self.cli('describe', 'db', '--json'))['database']
        self.assertEqual(info['listen'][0], '127.0.0.1')
        self.assertEqual(info['backups'][0]['last']['ok'], True)

    @needs_root
    def test_a_database_user_passes_the_directories_of_a_umask_0077_daemon(self):
        import hashlib
        self.db_cleanup('lcum', 'db')
        base = Path('/var/lib/pm3')
        instance = base/'instances'/hashlib.sha256(str(self.home/'.pm3').encode()).hexdigest()[:12]
        # An installation made under the unit's UMask=0077: every directory 0700.
        closed = [base, base/'instances', base/'engines', base/'engines/postgres']
        for d in closed:
            d.mkdir(parents=True, exist_ok=True)
            os.chmod(d, 0o700)
        self.stop_daemon()
        old = os.umask(0o077)
        try:
            self.start_daemon()
        finally:
            os.umask(old)
        project = self.project('um')
        self.write_infra(project, 'project "lcum"\n',
                         'database "db" {\n    engine "postgres 18"\n}\n',
                         self.block('api', uses='"db"'))
        reply = self.apply_json(project)
        self.assertTrue(reply['ok'], json.dumps(reply))
        self.wait_runs(project, 'api', 1)
        self.wait_for(lambda: self.proc('db')['health'] == 'healthy', timeout=60)
        for d in closed + [instance, instance/'data', instance/'data/lcum', instance/'databases']:
            self.assertEqual(d.stat().st_mode & 0o011, 0o011, d)
        # Passing through, never listing.
        self.assertEqual(instance.stat().st_mode & 0o004, 0, instance)

    def test_up_starts_what_an_earlier_up_left_out_after_a_dependency_failed(self):
        project = self.project()
        self.write_infra(project, 'project "shop"\n',
                         self.job(project, 'migrate', 'sh -c "test -f ready"', schedule='"@daily"'),
                         self.block('api', depends_on='"migrate"'),
                         self.block('sim', depends_on='"api"'))
        reply = self.apply_json(project)
        self.assertFalse(reply['ok'])
        self.assertIn('which it depends on, failed', json.dumps(reply))
        self.assertEqual(self.worker_runs(project, 'api'), [])
        # The cause is gone; the file is the same. What it describes is brought about.
        (project/'ready').write_text('')
        reply = self.apply_json(project)
        self.assertTrue(reply['ok'], json.dumps(reply))
        notes = {e['name']: e.get('note') or '' for e in reply['plan']}
        self.assertIn('will be started', notes['api'])
        self.assertIn('will be started', notes['sim'])
        self.wait_runs(project, 'api', 1)
        self.wait_runs(project, 'sim', 1)
        self.wait_for(lambda: self.proc('sim')['status'] == 'running')
        # Once running, nothing more to do.
        self.assertEqual(set(self.changes(self.apply_json(project)).values()), {'unchanged'})
        self.assertEqual(len(self.worker_runs(project, 'sim')), 1)

    # --- 0.8.2: mongodb ----------------------------------------------------

    def up_slow(self, project):
        """`up` that may download an engine build first."""
        result = subprocess.run([CLI, 'up', str(project/'infra.pm3.kdl'), '--json'], env=self.env, cwd=self.home,
                                text=True, capture_output=True, timeout=900)
        reply = json.loads(result.stdout)
        self.assertTrue(reply['ok'], result.stdout+result.stderr+self.daemon_log())
        return reply

    def mongo(self, url, js, name='db'):
        """mongosh of the build the database runs on, connected with `url`."""
        build = Path('/var/lib/pm3/engines')/json.loads(self.cli('describe', name, '--json'))['database']['build']
        out = subprocess.run([str(build/'bin/mongosh'), '--nodb', '--quiet', '--norc', '--eval',
                              f'db = connect(process.env.U); {js}'],
                             capture_output=True, text=True, timeout=60,
                             env={'U': url, 'DO_NOT_TRACK': '1', 'HOME': str(self.home), 'PATH': '/usr/bin:/bin'})
        return out.returncode, (out.stdout + out.stderr).strip()

    def mongo_ok(self, url, js, name='db'):
        code, out = self.mongo(url, js, name)
        self.assertEqual(code, 0, out)
        return out.splitlines()[-1] if out else ''

    def mongo_healthy(self, name='db', timeout=180):
        self.wait_for(lambda: self.proc(name)['health'] == 'healthy', timeout=timeout)

    @needs_root
    def test_mongodb_is_given_to_its_users_backed_up_imported_and_rotated(self):
        self.db_cleanup('lcmg', 'db')
        project = self.project('mg')
        self.write_infra(project, 'project "lcmg"\n',
                         'database "db" {\n    engine "mongodb 8"\n    databases "shop" "stats"\n'
                         '    backup "0 3 * * *"\n}\n',
                         self.block('api', uses='"db"'))
        self.up_slow(project)
        api = self.wait_runs(project, 'api', 1)
        url = api['env']['MONGODB_URI']
        self.assertEqual(api['env']['DATABASE_URL'], url)
        self.assertRegex(url, r'^mongodb://lcmg:[^@]+@127\.0\.0\.1:\d+/shop\?authSource=shop&directConnection=true$')
        self.mongo_healthy()
        # A replica set of one: transactions work.
        self.mongo_ok(url, 'db.t.insertMany([...Array(500).keys()].map(i => ({v: i}))); '
                           's = db.getMongo().startSession(); s.startTransaction(); '
                           's.getDatabase("shop").t.insertOne({v: -1}); s.abortTransaction(); print(db.t.countDocuments())')
        self.assertEqual(self.mongo_ok(url, 'print(db.t.countDocuments())'), '500')
        # Its own data only: the server's databases are closed to it.
        code, out = self.mongo(url, 'db.getSiblingDB("admin").system.users.find().toArray()')
        self.assertNotEqual(code, 0, out)
        # Only pm3 may sign in on the socket: the server is not reachable from outside.
        info = json.loads(self.cli('describe', 'db', '--json'))['database']
        self.assertEqual(info['listen'][0], '127.0.0.1')
        # Backup, loss, restore.
        self.cli('db', 'backup', 'db')
        self.mongo_ok(url, 'db.t.deleteMany({})')
        self.cli('db', 'restore', 'db', '--yes')
        self.assertEqual(self.mongo_ok(url, 'print(db.t.countDocuments())'), '500')
        row = self.ls_entity('db')['backups'][0]
        self.assertEqual(row['last_run']['result'], 'ok')
        # An import from another server: here, its own first database into the second.
        out = self.cli('db', 'import', 'db', '--from', url, '--database', 'stats', '--yes')
        self.assertNotIn(url.split(':')[2].split('@')[0], out)
        self.assertEqual(self.mongo_ok(url, 'print(db.getSiblingDB("stats").t.countDocuments())'), '500')
        # A file: the backup's archive of the first database, into the second again.
        import hashlib
        base = Path('/var/lib/pm3/instances')/hashlib.sha256(str(self.home/'.pm3').encode()).hexdigest()[:12]
        archive = next(base.rglob('*-shop.archive.zst'))
        self.mongo_ok(url, 'db.getSiblingDB("stats").t.drop()')
        self.cli('db', 'import', 'db', '--from-file', str(archive), '--database', 'stats', '--yes')
        self.assertEqual(self.mongo_ok(url, 'print(db.getSiblingDB("stats").t.countDocuments())'), '500')
        # A new password: the old one no longer signs in, the new one does.
        self.cli('db', 'rotate', 'db')
        new = json.loads(self.cli('--json', 'db', 'url', 'db', '--reveal'))['url']
        self.assertNotEqual(new, url)
        self.assertNotEqual(self.mongo(url, 'db.t.findOne()')[0], 0)
        self.assertEqual(self.mongo_ok(new, 'print(db.t.countDocuments())'), '500')
        self.assertEqual(self.mongo_ok(new, 'print(db.getSiblingDB("stats").t.countDocuments())'), '500')

    def test_check_says_what_mongodb_cannot_do(self):
        project = self.project('mgc')
        self.write_infra(project, 'project "lcmgc"\n',
                         'database "db" {\n    engine "mongodb 8"\n    allow "10.0.0.0/8"\n}\n')
        out = subprocess.run([CLI, 'check', str(project/'infra.pm3.kdl')], env=self.env, cwd=project, text=True, capture_output=True, timeout=30)
        self.assertNotEqual(out.returncode, 0, out.stdout)
        self.assertIn('allow', out.stdout + out.stderr)
        self.write_infra(project, 'project "lcmgc"\n',
                         'database "db" {\n    engine "mongodb 8"\n    auth #false\n}\n')
        out = subprocess.run([CLI, 'check', str(project/'infra.pm3.kdl')], env=self.env, cwd=project, text=True, capture_output=True, timeout=30)
        self.assertEqual(out.returncode, 0, out.stdout + out.stderr)
        self.assertIn('without access control', out.stdout + out.stderr)

    @needs_root
    def test_mongodb_takes_a_minor_update_and_a_major_upgrade_with_its_data(self):
        self.db_cleanup('lcmu', 'db')
        project = self.project('mu')
        infra = project/'infra.pm3.kdl'
        self.write_infra(project, 'project "lcmu"\n',
                         'database "db" {\n    engine "mongodb 8.0.38"\n}\n',
                         self.block('api', uses='"db"'))
        self.up_slow(project)
        url = self.wait_runs(project, 'api', 1)['env']['MONGODB_URI']
        self.mongo_healthy()
        self.mongo_ok(url, 'db.t.insertOne({v: "kept"})')
        # The major version alone: updates are followed.
        infra.write_text(infra.read_text().replace('mongodb 8.0.38', 'mongodb 8'))
        self.up_slow(project)
        self.mongo_healthy()
        said = self.cli('db', 'update', 'db')
        self.assertRegex(said, r'8\.0\.38 → 8\.0\.\d+')
        done = subprocess.run([CLI, 'db', 'update', 'db', '--now'], env=self.env, cwd=self.home,
                              text=True, capture_output=True, timeout=900)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.mongo_healthy()
        self.assertEqual(self.mongo_ok(url, 'print(db.t.findOne().v)'), 'kept')
        self.assertNotIn('8.0.38', json.loads(self.cli('describe', 'db', '--json'))['database']['build'])
        # Another series: it takes the data along and its features.
        infra.write_text(infra.read_text().replace('mongodb 8"', 'mongodb 9"'))
        self.up_slow(project)
        self.mongo_healthy()
        self.assertIn('pm3 db upgrade db --to 9', self.cli('ls'))
        up = subprocess.run([CLI, 'db', 'upgrade', 'db', '--to', '9', '--yes'], env=self.env, cwd=self.home,
                            text=True, capture_output=True, timeout=900)
        self.assertEqual(up.returncode, 0, up.stdout + up.stderr)
        self.assertRegex(up.stdout, r'mongodb 8\.0\.[\d]+ → 9\.')
        self.mongo_healthy()
        self.assertEqual(self.mongo_ok(url, 'print(db.t.findOne().v)'), 'kept')
        # The data took on the new series' features.
        import hashlib
        base = Path('/var/lib/pm3/instances')/hashlib.sha256(str(self.home/'.pm3').encode()).hexdigest()[:12]
        log = next(base.rglob('upgrade.log')).read_text()
        self.assertIn('featureCompatibilityVersion 9.0\n', log)
        self.assertIn('removed', self.cli('db', 'upgrade', 'db', '--finish'))

    def test_alerts_reach_a_webhook_and_metrics_are_served(self):
        import http.server, threading, urllib.request
        got = []

        class Hook(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                got.append(self.rfile.read(int(self.headers['Content-Length'])).decode())
                self.send_response(200)
                self.end_headers()

            def log_message(self, *a):
                pass
        hook_port, metrics_port = free_ports(1), free_ports(1)
        server = http.server.ThreadingHTTPServer(('127.0.0.1', hook_port), Hook)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        (self.home/'.pm3/.env').write_text(f'HOOK_URL="http://127.0.0.1:{hook_port}/pm3"\n')
        (self.home/'.pm3/pm3.kdl').write_text(
            f'notify "webhook" url-env="HOOK_URL"\nmetrics {{\n    prometheus "127.0.0.1:{metrics_port}"\n}}\n')
        self.stop_daemon()
        self.start_daemon()
        self.assertIn('webhook', self.cli('notify', 'test'))
        self.wait_for(lambda: got)
        self.assertIn('test', got[0].lower())
        self.start_app()

        def scrape():
            try:
                with urllib.request.urlopen(f'http://127.0.0.1:{metrics_port}/metrics', timeout=2) as r:
                    return r.read().decode()
            except OSError:
                return ''
        self.wait_for(lambda: 'name="probe"' in scrape(), timeout=20)
        self.assertRegex(scrape(), r'pm3_up\{[^}]*name="probe"[^}]*\} 1')
        self.assertRegex(scrape(), r'pm3_server_memory_bytes\{kind="total"\} [1-9]')

    def test_schema_explain_and_check_problems_for_tools(self):
        schema = json.loads(self.cli('--json', 'schema'))
        names = [n['name'] for n in schema['files']['infra.pm3.kdl']]
        self.assertEqual(names, ['project', 'process', 'cluster', 'job', 'database'])
        self.assertIn('s3://', self.cli('explain', 'database.backup.to'))
        wrong = self.run_cli('explain', 'database.bakup')
        self.assertNotEqual(wrong.returncode, 0)
        self.assertIn("did you mean 'backup'", wrong.stdout + wrong.stderr)
        project = self.project('ck')
        self.write_infra(project, 'project "shop"\n', self.block('api', restrat='"always"'))
        out = self.run_cli('--json', 'check', str(project/'infra.pm3.kdl'))
        self.assertEqual(out.returncode, 1)
        problem = json.loads(out.stdout)['files'][0]['problems'][0]
        self.assertEqual((problem['code'], problem['fix']['replace'], problem['fix']['with']),
                         ('unknown-setting', 'restrat', 'restart'))


if __name__ == '__main__':
    unittest.main(argv=[sys.argv[0], *options.tests], verbosity=2)
