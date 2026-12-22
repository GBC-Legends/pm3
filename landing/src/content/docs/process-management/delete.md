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

`pm3 delete` stops the process if it is running and removes it from the daemon's list. `pm3 remove` and `pm3 rm` are aliases.

Deleting changes only the live list. If the process was part of your saved list, run `pm3 save` afterwards — otherwise it comes back the next time the saved list is restored.

```sh
pm3 delete old-worker
pm3 save
```

Deleting a process does not remove its log files from `~/.pm3/processes/NAME/`. Delete that directory yourself if you no longer need them.
