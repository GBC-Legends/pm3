---
title: Health checks
description: Tell pm3 how to see that an application works - over HTTP, TCP, a command or sd_notify - and restart it when it stops answering.
order: 10
---

# Health checks

A running process is not always a working one: a server can hang, lose its database or stop answering. A health check tells pm3 how to see that the application does its job. pm3 then shows the state in `pm3 ls`, restarts an application that becomes unhealthy, and waits for `healthy` where order matters: in `depends-on`, `pm3 up` and `pm3 reload`.

```kdl
cluster "web" {
    run "node web.js"
    instances 4
    port 3000
    health "http://127.0.0.1:{port}/health"
}
```

A health check is a setting of a `process` or a `cluster` in a [project file](/docs/process-management/projects/). A job has none.

## Four kinds of check

| Check | Passes when |
| --- | --- |
| `health "http://127.0.0.1:{port}/health"` | The application answers the HTTP request with a status in `expect-status`, `200-299` by default. |
| `health "tcp:{port}"` | A TCP connection to the port is accepted. `tcp:3000` and `tcp:127.0.0.1:3000` work too; without a host it is `127.0.0.1`. |
| `health "cmd: ./check.sh"` | The command exits with 0. |
| `health "notify"` | The application sends `READY=1` over the sd_notify protocol. |

`{port}` is replaced by the entity's `port`, and in a cluster by each instance's own port, so each instance is checked on its own. A check with `{port}` and no `port` setting is an error.

- **http** sends a plain HTTP/1.1 request; `https://` is not supported, so check the application on its own port on `127.0.0.1`. Without `body-regex` only the status line is read.
- **cmd** runs the command without a shell, in the entity's working directory and with the variables of its `.env`, plus `PORT` when it has a port. Its output is discarded.
- **notify** works on Linux. pm3 sets `NOTIFY_SOCKET` for the application, as systemd does for `Type=notify` services, and waits for a `READY=1` message on it. Libraries for sd_notify exist for most languages; from a shell script, `systemd-notify --ready` sends it. Once the message has come, the application stays healthy, and no more checks are made.

`pm3 init` writes `health "tcp:{port}"` for a web application, with the HTTP check in a comment for when the application has a `/health` route.

## Settings

The one-line form is usually enough. To change how often and how strictly it checks, give the check a block. Every setting in it is optional:

```kdl
process "api" {
    run "node server.js"
    port 3000
    health "http://127.0.0.1:{port}/ready" {
        interval "5s"
        timeout "2s"
        retries 3
        start-period "1m"
        expect-status "200"
        body-regex "\"status\":\"ok\""
        headers {
            Authorization "Bearer health-check-token"
        }
        max-response "500ms"
        on-unhealthy "restart"
    }
}
```

| Setting | Default | Meaning |
| --- | --- | --- |
| `interval` | `"10s"` | Time between checks. |
| `timeout` | `"3s"` | A check that takes longer fails. |
| `retries` | `3` | Failures in a row that make it `unhealthy`. |
| `passes` | `1` | Successes in a row that make it `healthy`. |
| `start-period` | `"30s"` | After a start, failures in this time do not count. |
| `start-interval` | `"1s"` | Time between checks while it is still `starting`. |
| `method` | `"GET"` | HTTP only: `GET`, `HEAD`, `POST`, `PUT` or `OPTIONS`. |
| `expect-status` | `"200-299"` | HTTP only: one code (`"200"`) or a range. |
| `body-regex` | none | HTTP only: the body must match this regular expression. |
| `headers` | none | HTTP only: headers to send, one per line: `Name "value"`. |
| `max-response` | none | HTTP only: an answer slower than this fails. |
| `on-unhealthy` | `"restart"` | `"restart"` restarts the application when it becomes unhealthy; `"none"` only shows it. |

An unknown setting in the block is an error with a suggestion, like any other setting. `health #null` means no check.

## States

The states follow Docker's:

- **starting**: after each start. Checks run every `start-interval`. Failures within `start-period` do not count.
- **healthy**: `passes` checks in a row have passed. Checks now run every `interval`.
- **unhealthy**: `retries` checks in a row have failed. `passes` successes in a row make it healthy again.

`pm3 ls` shows the state in the status column (`● healthy`, `× unhealthy`), and a cluster line counts its healthy instances, `● 3/4 healthy`. `pm3 describe` shows the check, the state and why the last check failed:

```text
│ health │ http://127.0.0.1:{port}/health · unhealthy · last: GET /health → 503 ×3 │
```

When an application becomes unhealthy and `on-unhealthy` is `"restart"`, pm3 restarts it the normal way: `SIGTERM`, then `SIGKILL` after its kill timeout. In a cluster only that instance restarts. The reason is shown in `pm3 describe` and written to the log:

```text
[pm3] restarted: unhealthy: GET /health → 503 ×3
```

Other reasons a check fails read the same way: `GET /health timed out`, `GET /health took 1200 ms (max-response 500 ms)`, `GET /health → 200, body does not match ...`, `tcp 127.0.0.1:3000: Connection refused`, `cmd ./check.sh exited with 1`.

## Waiting for healthy

`pm3 up`, `depends-on` and `pm3 reload` wait until an application is ready before they go on. With a health check, ready means `healthy`. Without one, it means running for its `min-uptime` (1 second by default).

```kdl
process "db" {
    run "./bin/db"
    health "notify"
}

process "api" {
    run "node server.js"
    depends-on "db"
}
```

Here `api` starts only after `db` has sent `READY=1`. If an application exits, becomes unhealthy, or is not healthy within its start period plus a few check intervals, the wait fails with the reason, such as `db did not become healthy within 1m13s` with the default settings, and what depends on it is not started.
