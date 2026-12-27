---
title: Environment variables
description: Each process gets exactly the variables in its own ~/.pm3/processes/NAME/.env file.
order: 1
---

# Environment variables

A process gets exactly the variables in its own file, `~/.pm3/processes/NAME/.env`, and nothing else: not the daemon's environment, not [`pm3.env`](/docs/configuration/pm3-env/), not another process's variables.

## Setting variables at start

Pass `--env KEY=VALUE` (or `-e`) to `pm3 start`. It can be repeated:

```sh
pm3 start --name api --env PORT=3000 --env NODE_ENV=production server.js
```

To take many variables from a file you already have, use `--env-file`. It reads `KEY=value` lines in the [format below](#format); `--env` values win over it:

```sh
pm3 start --name api --env-file .env.production -e PORT=3001 server.js
```

The values are written to the process's `.env` file. A malformed line in the `--env-file` is an error that names the file and the problem, and nothing is started.

## How the file is created

`pm3 start` creates the file, with mode 0600, from:

1. a small base taken from the daemon's environment: `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `LANG`, `LANGUAGE`, `LC_ALL`, `TZ` and `TMPDIR`, when they are set;
2. the app defaults from [`~/.pm3/pm3.env`](/docs/configuration/pm3-env/#app-defaults);
3. `PYTHONUNBUFFERED=1`, so Python output reaches the logs without delay;
4. the variables of `--env-file`;
5. the `--env` values.

If the file already exists, it is kept, and the `--env-file` and `--env` values are set in it.

## Changing variables

The file is read at every start and restart. Edit it, then restart the process:

```sh
nano ~/.pm3/processes/api/.env
pm3 restart api
```

For a process that comes from an [infra file](/docs/process-management/infra-file/#environments) (0.5.0), change the project's env file and run `pm3 apply` instead: apply writes this file and replaces edits made to it.

## Format

One `KEY=value` per line:

```sh
# ~/.pm3/processes/api/.env
PATH=/usr/local/bin:/usr/bin:/bin
HOME=/home/app
PORT=3000
GREETING="hello world"   # double quotes: \n \t \" \\ \$ escapes
RAW='$NOT_EXPANDED'      # single quotes: literal
```

- Lines starting with `#` are comments. An `export ` prefix is allowed.
- There is no `$VAR` expansion: the process gets what is written.
- If a name appears twice, the later line wins.

## Seeing a process's variables

[`pm3 describe NAME`](/docs/reference/cli/#pm3-describe) lists the names of the variables, not their values, and the path of the `.env` file.

## Removing the file

`pm3 delete` removes the `.env` file together with the process. If the process comes back from a saved list later, it gets a new file from the base.

## Processes saved by older versions

Definitions saved by 0.2 (`NAME.json`) and 0.1 (`NAME.proc`) can contain environment variables. When the daemon reads such a file, it moves the variables into the process's `.env`. See [Save and revive](/docs/process-management/save-and-revive/#older-saved-files).
