---
title: Starting processes
description: Start executables and scripts with pm3 start, name them, pass arguments and limit log size.
order: 1
---

# Starting processes

```sh
pm3 start PROGRAM [ARGS...] [--name NAME] [--interpreter INTERPRETER] [--max-size MB]
```

`pm3 start` asks your daemon to launch a program and keep track of it. The process starts in the background and appears in `pm3 list`.

## The working directory

The process runs in the directory **you ran `pm3 start` from**. Relative paths inside your app resolve from there, so start it from the app's own folder:

```sh
cd /srv/api
pm3 start server.js
```

## Naming processes

Without `--name`, the process is named after the file without its extension — `server.js` becomes `server`. Names must be unique: starting a second process with a name that already exists is refused.

```sh
pm3 start server.js --name api
```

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

Anything else is run directly, so binaries and scripts with a shebang line work as long as they are executable.

Use `--interpreter` to pick a different one:

```sh
pm3 start app.py --interpreter /opt/venvs/app/bin/python
pm3 start index.js --interpreter bun
```

The interpreter is looked up on **your** `PATH` when you run `pm3 start`, and its full path is stored. This matters for tools installed per shell session, such as nvm: the daemon runs under systemd and does not read `.bashrc`, so PM3 records the absolute path you had when you started the process.

## Passing arguments

Everything after the program is passed to it:

```sh
pm3 start ./bin/worker queue-a
```

If an argument starts with a dash, put `--` before the program's arguments so `pm3` does not try to read them as its own options:

```sh
pm3 start server.js --name api -- --port 3000
```

## Limiting log size

`--max-size` (or `-m`) sets the maximum size of each log file in megabytes. When a log grows past it, PM3 rotates the file. See [Logs](/docs/monitoring/logs/#log-rotation).

```sh
pm3 start server.js --name api --max-size 50
```

Without `--max-size`, logs are not rotated.

## Environment variables

Processes inherit the daemon's environment. To give every process of an account the same variables, add them to [`~/.pm3/pm3.env`](/docs/configuration/pm3-env/).

## Keeping processes across reboots

Starting a process does not save it. Run [`pm3 save`](/docs/process-management/save-and-revive/) when your list looks the way you want it after a reboot.

## Automatic restarts

When a process exits on its own, PM3 starts it again. The first restart waits 100 ms and the wait doubles after each quick exit, up to 15 seconds. A run that lasts longer than a second resets the count. After 15 quick exits in a row the process is marked `ERRORED` and left alone until you run `pm3 restart`. `pm3 list` shows the number of restarts in the `↺` column.

The limits live in the process's saved definition, `~/.pm3/configs/NAME.json`, under `restart` (`autorestart`, `max_restarts`, `min_uptime_ms`) and `kill_timeout_ms`. Edit the file after `pm3 save` and run `pm3 revive` to apply it.
