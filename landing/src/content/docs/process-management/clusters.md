---
title: Clusters
description: Run several instances of one program, each on its own port, scale them, and reload them one at a time.
order: 8
---

# Clusters

A cluster runs several copies of one program. Each copy, an **instance**, is a process of its own with its own port, logs, restarts and health. pm3 gives each instance its port; the program opens it. Traffic does not pass through pm3.

```kdl
cluster "web" {
    run "node web.js"
    instances 4
    port 3000
    health "http://127.0.0.1:{port}/health"
}
```

```sh
pm3 up
```

Without a project file, `pm3 start` makes one with `--instances` (`-i`). pm3's `--port` goes before the program; after the program, `--port` is the program's own argument, as in PM2:

```sh
pm3 start -i 4 --port 3000 --name web web.js
```

## Instances and ports

Instance `k` runs from 0 to N-1 and gets these variables on top of its [`.env`](/docs/configuration/environment/):

| Variable | Value |
| --- | --- |
| `PM3_INSTANCE` | `k` |
| `PM3_INSTANCES` | N, the number of instances |
| `PORT` | `port + k`, when the cluster has a `port` |
| `PM3_INSTANCE_PORT` | `port + k`, when the cluster has a `port` |

With `instances 4` and `port 3000` the instances listen on 3000, 3001, 3002 and 3003, as `increment_var` does in PM2. Instance `k` always gets `port + k`, after a restart and after a scale too. A `PORT` in the `.env` file does not reach the instances: the one pm3 sets wins.

A process (not a cluster) with `port 3000` gets `PORT=3000`, unless its `.env` already sets `PORT`.

Before an instance starts, pm3 checks that its port is free on `127.0.0.1` and `0.0.0.0`. If it is taken, the start fails and names the process that holds it, read from `/proc/net/tcp`:

```text
port 3001 is already in use (by PID 4121, node)
  hint: pm3 gives web:1 port 3001; stop what listens there, or change `port`
```

In a project file, two entities whose port ranges overlap are an error of `pm3 check` and `pm3 up`.

`{port}` in a [health check](/docs/process-management/health/) is the instance's own port, so each instance is checked on its own.

## Put a proxy in front

pm3 has no load balancer. To serve the instances on one address, put a reverse proxy such as nginx, Caddy or Ferron in front and list the instance ports:

```nginx
upstream web {
    server 127.0.0.1:3000;
    server 127.0.0.1:3001;
    server 127.0.0.1:3002;
    server 127.0.0.1:3003;
}

server {
    listen 80;
    location / {
        proxy_pass http://web;
    }
}
```

When one instance restarts, the proxy sends its requests to the others. After a `pm3 scale`, add or remove the ports in the proxy's configuration.

## Addressing instances

A cluster has one ID for all its instances. `pm3 ls` shows the instances as `ID:k`:

| Selector | Matches |
| --- | --- |
| `web` or `2` | Every instance of the cluster. |
| `web:2` or `2:2` | Instance 2 only. |

```sh
pm3 stop web          # every instance
pm3 stop web:2        # one instance
pm3 restart 2:1
pm3 logs web:1
pm3 describe web:1
```

`pm3 stop`, `restart`, `reset` and `delete` with the cluster's name or ID act on every instance. An instance that does not exist is an error: `web has no instance 7`. One instance cannot be deleted on its own; `pm3 delete web:1` says to scale instead.

## Scale

```sh
pm3 scale web 6     # six instances
pm3 scale web +2    # two more
pm3 scale web -1    # one less
```

New instances get the next ports and start. Extra ones are stopped from the highest `k` down, each with its kill timeout. The other instances keep running.

The new number is saved at once. For a cluster from a project file, the file still says the old number. `pm3 ls` marks the difference on the cluster line, `● 6/4* healthy`, with a note under the table:

```text
* web runs 6 instances; its file says 4 (pm3 up goes back to 4; or write instances 6 in the file)
```

The next `pm3 up` goes back to the number in the file. Going back stops or adds only the instances that differ; the others keep running.

To keep the new number, change `instances` in the file.

## Reload one at a time

```sh
pm3 reload web
```

`pm3 reload` restarts the instances one at a time. The next one is restarted only when the one before it is ready: `healthy` if the cluster has a [health check](/docs/process-management/health/), otherwise running for its `min-uptime` (1 second by default). Each instance has its own port, so while one restarts the others keep serving, and a proxy in front sends requests to them.

If an instance does not get ready, the reload stops there: the instances after it keep running the old version, and the result says why:

```text
√ web:0 (2) reloaded in 1.2 s · restarted; ready
× web:1 (2)  web:1 is unhealthy: GET /health → 503 ×3
    hint: the copies after it still run the old version; see: pm3 logs NAME
× web:2 (2)  not restarted: the reload stopped
    because  web:1 is unhealthy: GET /health → 503 ×3
```

`pm3 reload` also takes processes and `@project`: each is restarted and waited for in turn. A job has nothing running to reload. `pm3` waits up to 15 minutes for a reload to finish; `--timeout` changes that.

`pm3 up` restarts a changed cluster the same way, one instance at a time.

## Each instance on its own

- **Restarts.** An instance that exits is restarted on its own; the others are not touched. `RST` in `pm3 ls` counts per instance, and the cluster line adds them up.
- **Memory limit.** `max-memory` applies to each instance's process tree.
- **Health.** An instance that becomes unhealthy is restarted alone.
- **Files.** Instance 0 keeps its log files and metrics in `~/.pm3/processes/NAME/`, like a process, so a process that becomes a cluster keeps its history. Instance `k` uses `~/.pm3/processes/NAME/instances/k/`.

In `pm3 ls`, the cluster line shows the sum of the CPU and memory of its instances, the range of ports, and how many instances are healthy (`4/4 healthy`), or running when the cluster has no health check. `pm3 logs web` prefixes each line with the instance, `web:0 │`.
