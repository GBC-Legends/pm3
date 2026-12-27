---
title: Coming soon
description: Features that are planned or in progress and not yet available.
order: 2
---

# Coming soon

These features are being worked on. They are **not available** in current releases, and the details may change before they ship. Follow the [GitHub repository](https://github.com/StegailoDev/pm3) for progress.

Recently shipped: per-process [environment variables](/docs/configuration/environment/) and `pm3 describe` came with 0.3.0. The full list of shipped and planned work is on the [roadmap page](/roadmap/).

## Ecosystem file (pm3.toml)

Describe your processes — command, arguments, working directory, environment and log limits — in a `pm3.toml` file in your project and start them all with one command, instead of typing `pm3 start` options by hand. Today `pm3 save` writes one [KDL file per process](/docs/process-management/save-and-revive/#the-saved-files) that you can edit, but there is no project-level file.

## JSON output

A `--json` flag for commands such as `pm3 list`, so scripts and monitoring tools can read PM3's state without parsing tables.

## Have a request?

Open an issue on [GitHub](https://github.com/StegailoDev/pm3/issues) describing what you need.
