---
title: Metrics export
description: CPU, memory, restarts, uptime and backups of every process and database for Prometheus, VictoriaMetrics or any OpenTelemetry collector, free.
order: 5
---

# Metrics export

pm3 keeps a [year of CPU and memory](/docs/monitoring/metrics-history/) of each process and of the server for `pm3 metrics` and `pm3 monit`. For dashboards and long-term storage it also gives them out, in three ways set in `~/.pm3/pm3.kdl`:

```kdl
metrics {
    prometheus "127.0.0.1:9209"
    victoria "http://vm.internal:8428" headers-env="VM_HEADERS" interval="15s"
    otlp "https://otel.example.com:4318" headers-env="OTEL_HEADERS" interval="30s"
}
```

| Setting | What it does |
| --- | --- |
| `prometheus "ADDR:PORT"` | Serves `GET /metrics` in the Prometheus text format for a scraper. Keep it on loopback or a private address. |
| `victoria "URL"` | Pushes to VictoriaMetrics (`/api/v1/import/prometheus`). |
| `otlp "URL"` | Pushes OTLP/HTTP JSON (`/v1/metrics`) to an OpenTelemetry collector or any backend that takes it. |

`interval` is how often a push goes, 15 s by default. `headers-env` names a variable of `~/.pm3/.env` with headers as `Name=value,Other=value`, for a token or a tenant. A push that fails twice in a row is a [notice](/docs/monitoring/alerts/). The daemon reads `pm3.kdl` when it starts.

## The series

Series of an entity have `name`, `project` and `kind` labels, and `instance_index` for a copy of a cluster. The scraper or the push adds the host.

| Series | Meaning |
| --- | --- |
| `pm3_info` | pm3's version. |
| `pm3_up` | 1 while the entity runs (or a database is ready). |
| `pm3_status` | Its status as a label, value 1. |
| `pm3_cpu_percent` | CPU of the process tree. |
| `pm3_memory_bytes` | Memory of the process tree. |
| `pm3_restarts_total` | Restarts since it was started. |
| `pm3_uptime_seconds` | Time since the last start. |
| `pm3_backup_last_success_timestamp_seconds` | The newest good backup of each database. |
| `pm3_server_cpu_percent` | CPU of the whole server, all cores together (0 to 100). |
| `pm3_server_memory_bytes` | Memory of the server: `kind="used"` and `kind="total"`. |
| `pm3_server_disk_used_bytes`, `pm3_server_disk_size_bytes` | Each disk of the server, by `mount`. |
| `pm3_notices` | Active notices by level. |

```yaml
# prometheus.yml
scrape_configs:
  - job_name: pm3
    static_configs:
      - targets: ['127.0.0.1:9209']
```
