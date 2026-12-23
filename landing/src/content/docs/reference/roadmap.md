---
title: Coming soon
description: Features that are planned or in progress and not yet available.
order: 2
---

# Coming soon

These features are being worked on. They are **not available** in current releases, and the details may change before they ship. Follow the [GitHub repository](https://github.com/GBC-Legends/pm3) for progress.

## Ecosystem file (pm3.toml)

Describe your processes — command, arguments, working directory, environment and log limits — in a `pm3.toml` file and start them all with one command, instead of typing `pm3 start` options by hand.

## pm3 describe

A detailed view of a single process: its full command, working directory, log paths, restart policy and recent exit codes.

## JSON output

A `--json` flag for commands such as `pm3 list`, so scripts and monitoring tools can read PM3's state without parsing tables.

## Per-process environment variables

Today every process of an account shares the variables in [`~/.pm3/pm3.env`](/docs/configuration/pm3-env/). Setting variables for one process, from the command line or `pm3.toml`, is planned.

## Have a request?

Open an issue on [GitHub](https://github.com/GBC-Legends/pm3/issues) describing what you need.
