# Rust backend

The backend is moving from TypeScript to Rust one piece at a time. Each piece replaces a running
TypeScript one behind the same interface, and is switched on only when both have been shown to
answer alike. The database schema and its Prisma migrations do not change: both sides use them.

## Status

| Piece                                         | TypeScript                          | Rust        |
| --------------------------------------------- | ----------------------------------- | ----------- |
| Logging, redaction, serving, outgoing HTTP    | `packages/logging`, `packages/core` | `core`      |
| Web server: files, API proxy, screen proxy    | `apps/web/server`                   | `web`       |
| Computer supervisor and updater               | `infra/sandboxes`, `infra/updater`  | not started |
| Database access, sessions, encryption         | `packages/db`, `packages/auth`      | not started |
| API procedures, webhooks, bot API, MCP server | `apps/api`                          | not started |
| Jobs and sweeps                               | `apps/worker`                       | not started |
| Run engine, tools, computers, providers       | `packages/adapters`                 | not started |

No deployment uses the Rust web server yet. Compose, Railway and the desktop app still start the
TypeScript one.

## Web server

`rakazo-web [app folder]` serves the folder's `dist` and reads the environment
`standalone-server.ts` reads. It has been run on Linux only.

```bash
cd rust && cargo test && cargo clippy --all-targets
```

```bash
cd rust && cargo build --release && node web/parity/compare.mjs target/release/rakazo-web
```

The second command sends the same requests to both servers and prints every difference in what the
client, the API and the computer's screen receive, and in the log.

`web/generated` holds the screen markup, policies and routes taken from the TypeScript source.
`apps/web/server/rust-web-fixtures.test.ts` fails when they are out of date; run it with
`vitest -u` to write them again, then update the Rust side if its tests fail.

## Logging

`core/src/logging` writes the lines `packages/logging` writes and redacts them with the same
patterns. `packages/logging/src/rust-logging-fixtures.test.ts` takes the patterns and sample
results from the TypeScript source into `core/generated`; run it with `vitest -u` after changing
them. A logged failure has its name, message, code, status and causes, but no stack: Rust errors
do not carry one.

## Known differences

All deliberate:

- A client that closes a tunnelled screen socket is logged as the client, not as the upstream.
- A socket that errors after it opened is logged once, when it closes.
- SIGTERM also closes open WebSockets, so the process stops at once.
- TCP keepalive ends connections to peers that vanished, and a socket half closed for 30 seconds
  is closed.
- A screen authority answer over 256 KiB and a request or response head over 64 KiB are refused.

## Rules

- No `unsafe`, and no `unwrap`, `expect`, `panic` or unchecked indexing outside tests.
- Anything read from outside has a size limit or is streamed in fixed-size pieces.
- A spawned task has an owner: hold it in `OwnedTask`, or spawn it on `App::tasks` with the
  connection's `kill` token. `web/tests/lifecycle.rs` checks that nothing outlives its client.
