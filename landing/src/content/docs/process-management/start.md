---
title: Starting processes
description: Start executables and scripts with pm3 start, name them, pass arguments, set their environment and limit log size.
order: 1
---

# Starting processes

```sh
pm3 start [OPTIONS] PROGRAM [ARGS...]
```

`pm3 start` asks your daemon to launch a program and keep track of it. The process starts in the background and appears in `pm3 list`.

As with PM2, pm3's own options are recognised anywhere before `--`, before or after the program, and both `--name api` and `--name=api` work. Flags pm3 does not know go to the program:

```sh
pm3 start server.js --name api --port 3000
```

Here `--name api` is for pm3, and `server.js` gets `--port 3000`. Everything after `--` goes to the program unchanged, which is how you pass it a flag pm3 also has:

```sh
pm3 start app.js --name api -- --name x    # app.js gets --name x
```

## What you see

```text
$ pm3 start --name api server.js
✔ api (1) started in 9 ms
```

After the process is spawned, `pm3 start` watches it for about a second. If it exits in that time — a missing module, a port in use, a syntax error — you get the reason at once instead of a process that keeps restarting in the background:

```text
✔ api (1) started in 9 ms
✖ pm3: api exited right after it started
  status       restarting
  exit code    1
  last stderr  Error: listen EADDRINUSE: address already in use :::3000
  stderr log   /home/deploy/.pm3/processes/api/stderr.log
  hint: full output: pm3 logs api --nostream -n 100
  hint: definition and environment: pm3 describe api
```

`--no-wait` returns as soon as the daemon has spawned the program.

Before anything is sent to the daemon, `pm3 start` checks that the program exists. If it is not found you get the directories it searched and, if a file of that name is in the current directory, the command to run it (`pm3 start ./worker`). See [Errors](/docs/reference/cli/#errors).

## Options

| Option | Description |
| --- | --- |
| `-n`, `--name NAME` | Process name. Defaults to the file name without its extension. |
| `--interpreter PROGRAM` | Run the script with this interpreter instead of the one picked from the extension. |
| `--cwd DIR` | Working directory. Defaults to the current directory. |
| `-e`, `--env KEY=VALUE` | Set a variable in the process's `.env`. Repeatable. |
| `--env-file FILE` | Add the variables of a `KEY=value` file to the process's `.env`. |
| `-m`, `--max-size MB` | Rotate each log file at this size, in whole MiB (1 to 65 535; default 10). |
| `--no-autorestart` | Do not restart the program when it exits on its own. |
| `--kill-timeout DURATION` | How long `pm3 stop` waits after `SIGTERM` before `SIGKILL` (`10s`, `500ms`; default `5s`). |
| `--no-wait` | Do not watch the first second for a crash. |

## The working directory

The process runs in the directory **you ran `pm3 start` from**. Relative paths inside your app resolve from there, so start it from the app's own folder:

```sh
cd /srv/api
pm3 start server.js
```

`--cwd DIR` runs it in another directory instead. A relative `DIR` is resolved from the current directory, and it must exist:

```sh
pm3 start --cwd /srv/api /srv/api/server.js
```

Script paths are stored as absolute paths, so the saved definition does not depend on where you ran `pm3 start`.

## Naming processes

Without `--name`, the process is named after the file without its extension — `server.js` becomes `server`. Names may contain letters, digits, `.`, `_` and `-`.

```sh
pm3 start --name api server.js
```

Names must be unique: starting a process under the name of one that is running is refused, with a hint to `pm3 restart` it or to pick another name. If a stopped process has that name, `pm3 start` starts its existing definition again; `pm3 start api` (a name or id alone, with no file of that name in the current directory) does the same.

You can refer to a process by its **name** or its numeric **ID** in every other command.

## Scripts and interpreters

When the file has a known script extension, PM3 runs it with the matching interpreter:

| Extension | Interpreter |
| --- | --- |
| `.js`, `.mjs`, `.cjs` | `node` |
| `.ts`, `.tsx` | `ts-node` |
| `.py`, `.pyw` | `python3` |
| `.sh`, `.bash` | `bash` |
| `.zsh`, `.fish` | `zsh`, `fish` |
| `.rb` | `ruby` |
| `.php` | `php` |
| `.pl` | `perl` |
| `.lua` | `lua` |

Anything else is run directly, so binaries and scripts with a `#!` line work as long as they are executable. If the file is not executable, the error suggests `chmod +x`; if it has no `#!` line, start it through its interpreter.

Use `--interpreter` to pick a different one:

```sh
pm3 start --interpreter /opt/venvs/app/bin/python app.py
pm3 start --interpreter bun index.js
pm3 start --interpreter bash ./deploy-hook
```

The interpreter is looked up on **your** `PATH` when you run `pm3 start`, and its full path is stored. This matters for tools installed per shell session, such as nvm: the daemon runs under systemd and does not read `.bashrc`, so PM3 records the absolute path you had when you started the process. If the interpreter is not found, the error lists the `PATH` it searched.

## Passing arguments

Words after the program are passed to it, and so are flags pm3 does not know. Anything after `--` is passed as is, even if pm3 has an option of that name:

```sh
pm3 start ./bin/worker queue-a
pm3 start server.js --name api --port 3000 --host 0.0.0.0
pm3 start ./bin/tool -- --env production --cwd /tmp
```

## Limiting log size

`--max-size` (or `-m`) sets the maximum size of each log file in whole megabytes, at least 1. When a log would grow past it, PM3 rotates the file into a gzip archive. The default is 10. See [Logs](/docs/monitoring/logs/#log-rotation).

```sh
pm3 start --name api --max-size 50 server.js
```

## Environment variables

Each process gets only the variables in its own file, `~/.pm3/processes/NAME/.env`. `pm3 start` creates it from a small base (`PATH`, `HOME`, `USER`, locale and a few more), the app defaults in [`~/.pm3/pm3.env`](/docs/configuration/pm3-env/), `PYTHONUNBUFFERED=1`, the variables of `--env-file` and the `--env` values, in that order, so `--env` wins:

```sh
pm3 start --name api --env-file .env.production -e PORT=3000 server.js
```

To change a variable later, edit the file and run `pm3 restart api`. See [Environment variables](/docs/configuration/environment/).

## Keeping processes across reboots

Starting a process does not save it. Run [`pm3 save`](/docs/process-management/save-and-revive/) when your list looks the way you want it after a reboot.

## Automatic restarts

When a process exits on its own, PM3 starts it again. The first restart waits 100 ms and the wait doubles after each quick exit, up to 15 seconds. A run that lasts longer than a second resets the count. After 15 quick exits in a row the process is marked `errored` and left alone until you run `pm3 restart`. `pm3 list` shows the number of restarts in the `↺` column.

`--no-autorestart` turns this off: the process is shown as `exited` with its exit code instead. `--kill-timeout` sets how long a stop waits for the process to exit.

The limits live in the process's saved definition, `~/.pm3/configs/NAME.kdl`, on the `restart` line (`autorestart`, `max-restarts`, `min-uptime-ms`) and the `kill-timeout-ms` line. Edit the file after `pm3 save`, check it with `pm3 check` and run `pm3 revive` to apply it. See [Save and revive](/docs/process-management/save-and-revive/#the-saved-files).

## Inspecting a process

```sh
pm3 describe api
```

`pm3 describe` (alias `show`) prints one process's status, last exit code, command line, working directory, the names of its environment variables (not their values), its `.env` file and its log files.
