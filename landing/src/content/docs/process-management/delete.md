---
title: Deleting processes
description: Remove processes from PM3 with pm3 delete.
order: 4
---

# Deleting processes

```sh
pm3 delete api
pm3 delete api worker
pm3 delete all
```

`pm3 delete` stops the process if it is running and removes it from the daemon's list, printing one line per process. `pm3 remove` and `pm3 rm` are aliases.

`pm3 delete all` lists the processes it would delete and asks for confirmation. Without a terminal — in a script or a pipe — it refuses unless you pass `--yes` (or `-y`):

```sh
pm3 delete all --yes
```

Deleting changes only the live list. If the process was part of your saved list, run `pm3 save` afterwards — otherwise it comes back the next time the saved list is restored.

```sh
pm3 delete old-worker
pm3 save
```

Deleting a process also removes its [`.env`](/docs/configuration/environment/) file and its metrics file, `metrics.pm3m`, and ends any `pm3 logs` session that follows only that process. If the saved list brings the process back later, it starts with a new `.env` built from the defaults.

Its log files stay in `~/.pm3/processes/NAME/`. Delete that directory yourself if you no longer need them.
