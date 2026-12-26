# tidepool

A small, fast key-value cache server with an HTTP API. Written in Go, no external dependencies.

## Features

- In-memory store with optional snapshot persistence
- TTL per key, with lazy and periodic expiry
- LRU eviction when the memory limit is reached
- Simple HTTP API: `GET`, `PUT`, `DELETE` on `/v1/keys/{key}`
- Prometheus metrics on `/metrics`
- Single static binary, about 6 MB

## Installation

```bash
go install github.com/example/tidepool/cmd/tidepool@latest
```

Or download a prebuilt binary from the releases page and put it somewhere on your `PATH`.

## Quick start

```bash
tidepool --listen :7070 --max-memory 512mb --snapshot ./data/tidepool.snap

curl -X PUT localhost:7070/v1/keys/greeting -d 'hello' -H 'X-TTL: 60'
curl localhost:7070/v1/keys/greeting
# hello
```

## Configuration

| Flag | Env var | Default | Description |
|------|---------|---------|-------------|
| `--listen` | `TIDEPOOL_LISTEN` | `:7070` | Address to listen on |
| `--max-memory` | `TIDEPOOL_MAX_MEMORY` | `256mb` | Evict least recently used keys above this limit |
| `--snapshot` | `TIDEPOOL_SNAPSHOT` | *(none)* | Path of the snapshot file. Persistence is off when empty |
| `--snapshot-interval` | `TIDEPOOL_SNAPSHOT_INTERVAL` | `5m` | How often to write a snapshot |
| `--log-level` | `TIDEPOOL_LOG_LEVEL` | `info` | One of `debug`, `info`, `warn`, `error` |

## How expiry works

Keys with a TTL are checked in two ways. A read of an expired key deletes it and returns 404. A background goroutine also samples 20 keys with a TTL every 100 ms and deletes the expired ones; if more than a quarter of the sample was expired it runs again immediately. This is the same approach Redis uses and keeps memory bounded without a full scan.

## Snapshots

When `--snapshot` is set, the server writes the whole store to a temporary file and renames it over the snapshot path, so a crash during a write never leaves a corrupt snapshot. On startup the snapshot is loaded if it exists. Keys whose TTL passed while the server was down are dropped during load.

Snapshots are not a replacement for a database. You can lose up to one snapshot interval of writes.

## Benchmarks

Measured on a 4-core laptop with `wrk -t4 -c64 -d30s`, 1 KB values:

| Operation | Requests/s | p99 latency |
|-----------|------------|-------------|
| GET (hit) | 182,000 | 1.1 ms |
| PUT | 141,000 | 1.6 ms |
| Mixed 90/10 | 171,000 | 1.3 ms |

## Limitations

- No clustering or replication
- No authentication; put it behind a reverse proxy if it is reachable from an untrusted network
- Values are limited to 8 MB

## Contributing

Bug reports and pull requests are welcome. Please run `go test ./...` and `golangci-lint run` before opening a pull request. For larger changes, open an issue first so we can agree on the approach.

## License

MIT
