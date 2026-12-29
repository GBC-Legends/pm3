---
title: Alerts
description: Telegram, Slack and webhook messages when a process crashes or gives up, a job fails, a backup fails, the disk fills up or a rule of yours is crossed; the same notices under pm3 ls.
order: 3
---

# Alerts

pm3 tells you when something needs a look, in two places: a line under `pm3 ls`, and a message to the channels of `~/.pm3/pm3.kdl`.

```
pm3 ls
…
× api: stopped restarting: exited 15 times in a row (code 1)
  pm3 logs api
▲ db: backup failed: s3 403 Forbidden
  pm3 logs db --backup
```

`×` is critical, `▲` a warning, `·` for your information. A notice goes away by itself when its cause does, and the channels get a "resolved" message.

## Channels

```kdl
// ~/.pm3/pm3.kdl
notify "telegram" token-env="TG_TOKEN" chat="-1001234567890"
notify "slack" webhook-env="SLACK_HOOK"
notify "webhook" url-env="ALERTS_URL"
```

```sh
# ~/.pm3/.env: the secrets, never the file
TG_TOKEN=123456:ABC…
SLACK_HOOK=https://hooks.slack.com/services/…
ALERTS_URL="https://example.com/pm3?key=…"
```

A value with spaces or `#` needs quotes in `.env`. The daemon reads `pm3.kdl` when it starts: `sudo systemctl restart pm3-$USER` after a change. Then check that each channel gets through:

```sh
pm3 notify test
```

A webhook gets JSON: `{"who": "api", "level": "critical", "text": "…", "host": "web-1", "at": 1798531200}`.

At most one message per entity every 5 minutes; the rest are counted into the next one. Critical and resolved messages always go. A message that cannot be sent waits in `~/.pm3/notify/queue.jsonl` and is tried again after 1, 5 and 30 minutes, then every 30 minutes for a day.

## What is reported

Always, with no rules written:

- a process that crashes, with its exit code, and one that stops restarting;
- a job whose last try failed or timed out;
- a backup that failed, an engine update that was rolled back, a database whose role or databases could not be made;
- the disk, see [The disk](#the-disk);
- a process that writes more than 25 MB of logs in 30 seconds;
- data that, at its growth of the last days, fills the disk within a week.

## Rules

Limits for every entity in `pm3.kdl`, or for one entity in its block of the project file, which wins over the global ones:

```kdl
alerts {
    memory "900M" for="5m"
    cpu "90%" for="10m"
    restarts 5 in="10m"
    disk "90%"
    backup-age "26h"
}
```

| Rule | Fires when |
| --- | --- |
| `memory "900M" for="5m"` | The process tree uses more than that for that long. |
| `cpu "90%" for="10m"` | The same for CPU. |
| `restarts 5 in="10m"` | It restarted that many times in that window. |
| `disk "90%"` | The disk of a database's data is fuller than that. |
| `backup-age "26h"` | A database's last good backup is older than that. |

## The disk

Every 30 seconds pm3 looks at each disk it writes to, blocks and inodes:

```kdl
disk {
    warn 85
    free 92
    critical 97
}
logs-max-total "1G"
```

| Level | Default | What pm3 does |
| --- | --- | --- |
| `warn` | 85 % | A notice and an alert. |
| `free` | 92 % | Removes old log archives (the newest stays) and local backups that were sent elsewhere; installs no engine. |
| `critical` | 97 % | A backup block without `to` makes no backup; one with `to` removes its local copy once sent. |

`logs-max-total` caps all logs together: past it, the oldest archives go first.
