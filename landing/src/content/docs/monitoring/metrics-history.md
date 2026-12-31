---
title: Metrics history
description: A year of CPU and memory for every process and for the server, in tiers of seconds, minutes and 15 minutes, each point with its average and peak.
order: 3
---

# Metrics history

The daemon samples the CPU and memory of every process, cluster instance, job and database once a second, and the server's own CPU, memory and disks as well. It keeps them in tiers, each coarser than the one before:

| Tier | A point every | Kept for | Size |
| --- | --- | --- | --- |
| 1 | second | 24 hours | 864 KB |
| 2 | minute | 30 days | 778 KB |
| 3 | 15 minutes | 400 days | 691 KB |

A point of a coarse tier holds the average and the maximum of the seconds it covers, and how many seconds it saw. So a minute when a process spent one second at 100% CPU shows that peak, though its average is low.

[`pm3 monit`](/docs/monitoring/monit/) draws the history as charts, and [`pm3 metrics`](/docs/reference/cli/#metrics) prints it:

```sh
pm3 metrics api --since 30d
pm3 metrics api --since 2h --step 5m
pm3 metrics --server --since 1y --json
```

```text
┌─────────────┬──────┬─────────┬──────────┬──────────┐
│ TIME (UTC)  │  CPU │ CPU MAX │      MEM │  MEM MAX │
├─────────────┼──────┼─────────┼──────────┼──────────┤
│ 12-01 00:00 │ 1.2% │   38.0% │ 210.4 MB │ 251.0 MB │
│ 12-01 12:00 │ 4.7% │   92.5% │ 231.9 MB │ 302.2 MB │
│ …           │      │         │          │          │
├─────────────┴──────┴─────────┴──────────┴──────────┤
│ 60 points of 12h                                   │
│ CPU avg 3.1% peak 92.5%                            │
│ MEM avg 220.8 MB peak 302.2 MB                     │
└────────────────────────────────────────────────────┘
```

`--since` takes seconds or a duration such as `15m`, `24h`, `30d` or `1y`. `--step` is the length of one point; without it the history is cut into about 60 points. The daemon answers from the coarsest tier that is fine enough and reaches back far enough, and rounds the step up to a whole number of that tier's points. A reply has at most 100 000 points.

## Settings

The tiers are set in `~/.pm3/pm3.kdl`, next to the [export](/docs/monitoring/metrics-export/):

```kdl
metrics {
    tier "1s" keep="7d"
    tier "1m" keep="90d"
    tier "1h" keep="5y"
}
```

Listing any tier replaces all three defaults. The rules:

- one to four tiers;
- a step from 1 second to 12 hours, in whole seconds;
- each step a multiple of the one before, and each tier kept longer than the one before;
- `keep` a whole number of steps, and at most 34 560 000 points a tier (400 days of seconds).

A process, cluster, job or database can have tiers of its own in the project file. They replace those of `pm3.kdl` for it alone:

```kdl
process "api" {
    run "node server.js"
    metrics {
        tier "1s" keep="365d"
    }
}
```

`pm3 check` refuses tiers that break the rules, with the line. A change of tiers does not restart anything: `pm3 up` shows the size of the new file, and the daemon rebuilds the file when the change arrives. `pm3.kdl` is read when the daemon starts.

## Files and their size

Each process keeps its history in `~/.pm3/processes/NAME/metrics.pm3m`, each cluster instance in `processes/NAME/instances/K/`, and the server in `~/.pm3/server/metrics.pm3m`. A file has a fixed size: 10 bytes a point for a tier of seconds, 18 bytes for a coarser one, plus a 64-byte header. With the default tiers that is 2.3 MB a file. A year of seconds is 315 MB a file, and `pm3 up` says when a file will be over 100 MB.

The file is created at full size but only written as points arrive, so on most file systems it takes disk space as it fills. A new point overwrites the one a full period earlier, so the file never grows and needs no cleanup. `pm3 delete` removes it.

A point of a coarse tier is written when its minute or quarter ends. After a restart, or a crash, the daemon rebuilds the point it was building from the seconds already on disk.

## Changing tiers and upgrading

When the tiers of a file change, or when the daemon finds a file of 0.8.0 (24 hours of seconds), it writes a new file beside the old one and replaces it. Each tier of the new file is filled from the finest data that covers it: seconds become minutes and quarters with their average and maximum, and nothing the new tiers can hold is lost. The daemon log says what it did:

```text
[pm3] metrics of api: the 0.8.0 layout (1s/24h) -> 1s/24h, 1m/30d, 15m/400d, 86400 points kept (180 ms)
```

Shortening a tier drops the points that no longer fit. If the disk has no room for the new file, the old one is kept and the daemon writes no new points to it until there is room.
