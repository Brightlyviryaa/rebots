# Rust backend

The backend is moving from TypeScript to Rust one piece at a time. Each piece replaces a running
TypeScript one behind the same interface, and is switched on only when both have been shown to
answer alike. The database schema and its Prisma migrations do not change: both sides use them.

## Status

| Piece                                         | TypeScript                          | Rust         |
| --------------------------------------------- | ----------------------------------- | ------------ |
| Logging, redaction, serving, outgoing HTTP    | `packages/logging`, `packages/core` | `core`       |
| Web server: files, API proxy, screen proxy    | `apps/web/server`                   | `web`        |
| Computer supervisor                           | `infra/sandboxes/supervisor`        | `supervisor` |
| Updater                                       | `infra/updater`                     | `updater`    |
| Database access, sessions, encryption         | `packages/db`, `packages/auth`      | not started  |
| API procedures, webhooks, bot API, MCP server | `apps/api`                          | not started  |
| Jobs and sweeps                               | `apps/worker`                       | not started  |
| Run engine, tools, computers, providers       | `packages/adapters`                 | not started  |

No deployment uses a Rust piece yet. Compose, Railway and the desktop app still start the
TypeScript ones.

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

## Computer supervisor

`rakazo-supervisor [repository]` reads the environment the TypeScript supervisor reads and talks to
Docker itself. The repository, by default the current folder, is where a relative `DATA_DIR` and
the computer image's sources are found. `rakazo-supervisor egress` prints what the running
supervisor found out about computers' egress. It runs on Linux only.

```bash
cd rust && cargo build --release && sudo node supervisor/parity/compare.mjs target/release/rakazo-supervisor
```

This plays the same scenarios to both supervisors on a Docker daemon in memory, and prints every
difference in what callers, Docker and the computers receive, and in the log. It needs root because
the homes it makes belong to the computers' user.

`supervisor/generated` holds the shell commands, names and limits taken from the TypeScript source.
`infra/sandboxes/supervisor/src/rust-supervisor-fixtures.test.ts` keeps them up to date the same
way.

## Updater

`rakazo-updater` reads the environment the TypeScript updater reads. It runs the host's `git` and
`docker` with the Compose and Buildx plugins, and on Linux only.

```bash
cd rust && cargo build --release -p rakazo-updater --bins --examples && node updater/parity/compare.mjs target/release
```

This plays the same updates, failures, rollbacks and scheduled updates to both updaters, with
stand-ins for `git` and `docker`. It prints every difference in what callers get, which commands
run with which environment, the `.env` after each step, and the log.

Set `MALLOC_MMAP_THRESHOLD_=131072` where it is deployed: the C library otherwise holds on to the
memory of a command's large output.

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
- A computer's id is one path segment to Docker. The TypeScript supervisor lets `..` in it reach
  other Docker paths.
- The supervisor keeps at most 256 MiB of a command's output, and reads JSON at most 128 levels
  deep. Streamed output has no limit.
- A request body the supervisor waits for longer than five minutes is refused.
- The updater refuses a request over 64 KiB, and before it stops it finishes every update, also one
  whose caller waited for the answer and left.
- A screen authority answer over 256 KiB and a request or response head over 64 KiB are refused.

## Rules

- No `unsafe`, and no `unwrap`, `expect`, `panic` or unchecked indexing outside tests.
- Anything read from outside has a size limit or is streamed in fixed-size pieces.
- A spawned task has an owner: hold it in `OwnedTask`, or spawn it on the web server's `App::tasks`
  with the connection's `kill` token. `web/tests/lifecycle.rs` checks that nothing outlives its
  client. The supervisor's `App::spawn` and `App::job` are for work that must go on without its
  client, and that ends by itself. The updater tracks its updates, and stops only after them.
