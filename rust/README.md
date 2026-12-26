# Rust backend

The backend is moving from TypeScript to Rust one piece at a time. Each piece replaces a running
TypeScript one behind the same interface, and is switched on only when both have been shown to
answer alike. The database schema and its Prisma migrations do not change: both sides use them.

## Status

| Piece                                      | TypeScript                              | Rust         |
| ------------------------------------------ | --------------------------------------- | ------------ |
| Logging, redaction, serving, outgoing HTTP | `packages/logging`, `packages/core`     | `core`       |
| Web server: files, API proxy, screen proxy | `apps/web/server`                       | `web`        |
| Computer supervisor                        | `infra/sandboxes/supervisor`            | `supervisor` |
| Updater                                    | `infra/updater`                         | `updater`    |
| API contract: validation, wire format      | `packages/contracts`, oRPC, Zod         | `contract`   |
| Database connections, scopes, encryption   | `packages/db/src/{database,encryption}` | `db`         |
| Tool servers (MCP): sign-in, their tools   | `packages/adapters/src/mcp`, MCP SDK    | `mcp`        |
| Apps connected through a provider          | `packages/adapters/src/providers`       | `connectors` |
| Memory services: settings, connecting      | `packages/adapters/src/memory`          | `memory`     |
| Agents of other assistants, read as bots   | `packages/core/src/agent-import`        | `imports`    |
| Bots' pictures, marks drawn on pictures    | `packages/core/src/avatars`, sharp      | `images`     |
| Sessions and the front of the API          | `apps/api/src/{auth,http}`              | `api`        |
| Procedures named in `api/src/routes`       | `apps/api/src/routes`                   | `api`        |
| Other procedures, webhooks, bot API, MCP   | `apps/api`                              | not started  |
| Sign-in                                    | `packages/auth`                         | not started  |
| Jobs and sweeps                            | `apps/worker`                           | not started  |
| Run engine, tools, computers, providers    | `packages/adapters`                     | not started  |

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

## Database

`db` is a library. It connects to Postgres and lends each statement a connection that reaches only
the rows of its Space and user, or all rows for a stated reason. It also retries conflicts, waits
out failovers, holds leases, and seals and opens the content columns. `pnpm db:migrate` and
the Prisma schema stay as they are, and so does the content migration command.

```bash
cd rust && cargo build -p rakazo-db --example parity && cd .. && npx tsx rust/db/parity/compare.mjs rust/target/debug
```

This runs both sides on one migrated database, which `DATABASE_URL` and `DATABASE_MIGRATION_URL`
name. It has to be made for this: the scenarios add rows and remove the key of queued messages. It
prints every difference in what each side seals, opens, finds, sees and is refused.
`RAKAZO_TEST_DATABASE_URL` lets `cargo test` run `db/tests/postgres.rs` on such a database too.

`db/generated` holds the encrypted columns and search samples taken from the TypeScript source.
`packages/db/src/encryption/rust-content-fixtures.test.ts` keeps them up to date the same way.

Search tokens depend on the Unicode version. `db/Cargo.toml` pins the one Node 24 has; change it
together with Node.

## API contract

`contract` checks every procedure's input and output as Zod does, with the same messages, and reads
and writes oRPC's wire format. `packages/contracts` stays the only place to change a schema:
`packages/contracts/src/rust-contract-fixtures.test.ts` writes them to `contract/generated`, and
fails when that is out of date. Run it with `vitest -u`. Schemas Rust checks that no procedure
names, such as what a phone answers, are listed in `rust-contract-shapes.ts`.

A rule written as code, such as a `refine` or a `transform`, is written again in
`contract/src/rules`. Its number there comes from its TypeScript text, so a changed rule has no Rust
version until someone looks at it, and `cargo test` names it. `contract/generated/rules.json` holds
the text.

```bash
cd rust && cargo build -p rakazo-contract --example contract && cd .. && npx tsx rust/contract/parity/compare.mjs rust/target/debug
```

This makes up inputs and outputs for every procedure, sends them through both sides, and prints
every difference in what they read, refuse and say, and the rules the values never tried. It prints
its seed too; `[rounds] [seed]` repeats a run.

## API

`rakazo-api` stands in front of the TypeScript API, which listens on another port that
`API_UPSTREAM` names. It answers the procedures in `api/src/routes` itself and passes everything
else on, streams and upgrades included. It takes the TypeScript API's settings.

It also passes on a call to a ported procedure that asks for something not ported yet, such as a
routine that watches an app or a sign-in in a protected browser, and one whose session it cannot
judge by reading alone: one to extend or end, one that opens no organization yet, or one of an
account that may not sign in. The TypeScript API has to trust the address `rakazo-api` calls from
(`TRUSTED_PROXIES`), because the caller's address arrives in `CLIENT_IP_HEADER`.

Files are kept in `DATA_DIR`, so both have to see the same folder there. A deployment that keeps
them in object storage passes everything about files on.

Stopping work, emptying a chat and archiving are passed on where a computer that is on has to be
stopped too, where a lesson is being shown on its screen, or where a memory service has to forget
the chat. So is taking someone out of a Space whose work is on such a computer, who controls a
screen there, or whose browser is paired while a computer of the Space is on. Nothing is changed
before that is known, except that someone taken out of an organization is a guest of it by then.

`api/generated` holds the model catalog, what each provider of models and computers needs, the
built-in skills and connector names; `packages/adapters/src/rust-adapter-fixtures.test.ts` writes all
but the last, so run it with `vitest -u` after changing those lists.

`core/src/yaml` is a port of the JavaScript package that reads `SKILL.md`, because people see its
errors and older skills depend on how it reads what is not quite YAML. `core/parity/yaml.mjs` and
`core/parity/skills.mjs` compare the two.

`images/generated` holds the artwork of bots' avatars, which
`packages/core/src/avatars/rust-avatar-fixtures.test.ts` writes. `images/parity` compares what the
two choose, draw and make small.

A new part of the contract is a module in `api/src/routes` that names its procedures, and a file in
`api/parity/domains` that calls them:

```bash
cd rust && cargo build -p rakazo-api && cd .. && node --import tsx rust/api/parity/compare.mjs rust/target/debug
```

This runs both APIs on one migrated database, which `DATABASE_URL` and `DATABASE_MIGRATION_URL` name,
and prints every difference in what they answer, log, signal and store. It adds people and Spaces and
leaves them, so use a database made for this. Names after the folder run only those domains;
`outage` runs only when named, because it closes the database to everyone, and so do `live-models`,
`model-probes`, `plan-limits`, `phone-alerts`, `favicons`, `tool-servers`, `tool-sign-ins`,
`tool-accounts`, `tool-sources`, `plugins`, `app-connections`, `suggested-apps`, `provider-logins`,
`memory-providers`, `near-memory`, `bot-imports` and `import-apps`, because both APIs then reach only
the services that `api/parity/providers.mjs` stands in for.

Requests to providers go through `HTTPS_PROXY`, `HTTP_PROXY` and `NO_PROXY` when they are set, and
the address is checked first, as in `packages/adapters/src/network`. The deployment's own services
are reached without a proxy.

## Tool servers

`rakazo-mcp` signs in to tool servers with OAuth, connects to them over HTTP and reads their tools.
The protocol itself is spoken by `rmcp`, the official MCP SDK for Rust. What is under it is our own:
which addresses may be reached, redirects, limits of size and time, and signing in. So is the older
way over server-sent events, which the SDK no longer has, and the mending of answers that the SDK
reads more strictly than the one for TypeScript, such as `[]` for an object without fields.

Signing in stays our own because both languages share what is stored. The SDK keeps it in another
shape and without the client's secret, always registers as a public client, and does not tell apart
why a server refused.

The crate takes the place of `packages/adapters/src/mcp/{mcp-transport,remote-mcp,
mcp-request-mode}.ts` and of the files in `oauth` beside them, except for the one that talks to the
database, which is `api/src/integrations/servers/broker`. Calling a tool and starting a server as a
command are not in it: where such servers are allowed, `rakazo-api` passes on what would start one.
Addresses, redirects, sizes and times have the limits TypeScript has. Dropping a session ends its
connections and everything that runs beside them. Read, an answer takes many times the space it had
as text, so all sessions together read at most 16 MiB of large answers at once.

`parity/sessions.mjs` connects both sides to the same good and hostile servers and compares the
tools or the failure, every request the servers saw, and the log:

```sh
cd rust
cargo build -p rakazo-mcp --example mcp_sessions
node --import tsx mcp/parity/sessions.mjs target/debug/examples/mcp_sessions
WRONG=1000 node --import tsx mcp/parity/sessions.mjs target/debug/examples/mcp_sessions
```

`parity/sign-ins.mjs` does so for signing in, and also compares where people are sent and what is
kept. `parity/materials.mjs` compares how what a sign-in holds goes together with what is stored:

```sh
cd rust
cargo build -p rakazo-mcp --example mcp_sign_ins
node --import tsx mcp/parity/sign-ins.mjs target/debug/examples/mcp_sign_ins
WRONG=1000 node --import tsx mcp/parity/sign-ins.mjs target/debug/examples/mcp_sign_ins
node --import tsx mcp/parity/materials.mjs target/debug/examples/mcp_sign_ins
```

`mcp/src/apis` makes tools of an API that describes itself with OpenAPI or GraphQL, as
`packages/adapters/src/integrations/{installed,graphql}-connectors.ts` do. `parity/sources.mjs`
compares what the two make of random descriptions:

```sh
cargo build -p rakazo-mcp --example api_sources
node --import tsx mcp/parity/sources.mjs target/debug/examples/api_sources
```

`api/src/integrations/plugins` reads plugins from public repositories and the lists of them, as
`packages/adapters/src/integrations/plugin-{connectors,marketplace}.ts` do. `parity/plugins.mjs`
compares what the two ask GitHub for and make of random repositories and lists:

```sh
cargo build -p rakazo-api --example plugins
node --import tsx api/parity/plugins.mjs target/debug/examples/plugins
```

## Connected apps

`rakazo-connectors` asks Composio, Pipedream and DigitalOcean's Action Gateway which apps there are,
which accounts someone signed in to and what tools these have, and begins and ends sign-ins, as
`packages/adapters/src/providers/integration` does. None of the three has an official client for
Rust, so it speaks their HTTP interfaces itself. Running a tool is not in it.
`api/src/integrations/connections` keeps what was connected.

`api/parity/app-providers.mjs` stands in for all three, with accounts that steps finish, end or
take away while an API is asking. The domains `app-connections` and `suggested-apps` also compare
what both sides asked the providers for and which accounts are left there.

## Logins from a member's password manager

`api/src/vault/logins` speaks the protocol of `docs/external-credentials.md`: it signs each request
for a provider's list, checks and decrypts the answer, and brings a member's vaults in step with
it. A test runs the protocol's own examples, `ecp1-vectors.json`. Filling a login into a page and
saving one at the provider belong to the run engine.

`api/parity/login-gateway.mjs` stands in for a provider and gives every wrong answer that the
protocol can refuse; the domain `provider-logins` compares what both sides then say and keep.

## Chat apps

`api/src/messaging` holds what members and administrators set up to write to bots from Slack,
Telegram and the like: the accounts they linked, the rooms and requests their bots answer, Slack
workspaces, phone numbers of their own, and the settings of each app. Neither Slack nor Telegram has
an official client for Rust, and only two calls are needed, so it asks them itself. Receiving and
sending messages stays with the TypeScript API, which reads the same rows, and so does accepting a
bot's request to connect, as that sends a message.

`generated/messaging.json` holds the fields of each app;
`packages/adapters/src/rust-adapter-fixtures.test.ts` writes it. `api/parity/chat-apps.mjs` stands in
for Slack and Telegram for the domains `messaging-workspaces`, `messaging-apps` and
`messaging-platforms`.

## Memory services

`rakazo-memory` checks the settings of a service that bots remember in and tries the connection, as
`packages/adapters/src/providers/memory` does. None of the services has an official client for Rust.
Serenity is a tool server, so `rakazo-mcp` talks to it; the others are asked over plain HTTP. Saving
to them and recalling from them belong to the run engine. `api/src/memory/providers` keeps what was
connected.

`generated/providers.json` holds the form of each service;
`packages/adapters/src/rust-adapter-fixtures.test.ts` writes it. `parity/settings.mjs` compares what
the two make of random settings, and `api/parity/memory-services.mjs` stands in for the services.
The domain `near-memory` runs where the operator allows servers on the deployment's own network:

```sh
cargo build -p rakazo-memory --example memory_settings
node --import tsx memory/parity/settings.mjs target/debug
```

## Importing agents

`rakazo-imports` reads what an OpenClaw or Hermes home, a Grok Bot or Rakazo export, or a document an
assistant wrote about itself offers for a bot. It keeps, follows and sends nothing;
`api/src/bots/import` makes the bot out of what was chosen, and `api/src/bots/sharing.rs` offers
templates of bots to others. An import that brings API keys or workspace files goes to the TypeScript
API, because connecting a provider and writing to a computer are not ported yet, and so do all where
tool servers may be started as commands.

`generated/assistants.json` holds the providers' key names and the files the other assistants write
for a new agent; `packages/core/src/agent-import/rust-import-fixtures.test.ts` writes it.
`parity/agents.mjs` compares what the two read in random agents, and `RANDOM_AGENTS=300` adds as many
to the domain `bot-imports`:

```sh
cargo build -p rakazo-imports --example agent_imports
node --import tsx imports/parity/agents.mjs target/debug 20000
```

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
- A value a TypeScript rule throws on, such as a wallet address that is no URL, is refused as
  invalid. TypeScript answers it with a server error.
- The API reads JSON at most 128 levels deep, and refuses files in a procedure's input: none takes
  one.
- A screen authority answer over 256 KiB and a request or response head over 64 KiB are refused.
- The database password is not looked up in `~/.pgpass`, and a connection string has to start with
  `postgres://` or `postgresql://`.
- A call that has begun is finished when its client leaves, but one that waits five minutes for its
  own body is refused.
- Apps may be told of a change just after the call that made it is answered, not just before.
- A spending period that starts at a midnight the clock shows twice starts at the first. TypeScript
  takes the one that suits the time of day.
- A page list cursor nobody was given, with a date or a position that is none, is refused as invalid.
- An updater or GitHub that sends the API elsewhere is not followed there.
- A saved value is not announced to the other processes: only a cache of remote values listens, and a
  deployment with one passes these calls on.
- A stored vault value that is no JSON is logged as such. TypeScript logs its first characters.
- The API does not start with a value for a local model, `RAKAZO_LIVE_MODEL_CATALOG` or
  `RAKAZO_OPENAI_COMPAT_ALLOW_PUBLIC` that means nothing. TypeScript fails when it first needs it.
- Disconnecting a model account empties the list of models the Rust API keeps, not the one another
  process keeps. That one lasts until it is due again.
- Asking which models a server has opens no saved connection when its address is none.
- Where the bots of a Space are placed is listed by Space, not in the order the database has them.
- The line over a reply reads the message it answers with another Markdown reader. It takes a row
  that starts with a mark such as `*` and has no leading `|` for a line of text, drops `#` that opens
  a heading's own text, and ends a footnote sooner. It takes a message of over 5,000 lines, 10,000
  marks or 100 levels as it is written; TypeScript fails on some of those.
- A passage quoted from a bot's message near a row of a table or a lone `~` can keep a line break or
  a space where TypeScript has another.
- The `run.send_timing` log line has no `run.pool_*` and `run.setup_*` measurements.
- Half an emoji in a request is read as `\ufffd`.
- One message to a group that is sent twice at once is added once. TypeScript can fail the second.
- A page of a chat before a place no message can have is the newest one. TypeScript fails.
- An upload whose client leaves is logged with status 499 and no error of its own, and one that
  takes over five minutes to arrive is refused.
- A schedule that is a date, as `Date` would read it, is refused as no schedule.
- The computer of a private bot's chat that ended is deleted by a worker, which is told at once, not
  by the API itself.
- A name, a sign-up reason or a mail preview that is cut in the middle of an emoji ends before it. TypeScript
  leaves half of the emoji there.
- A `SKILL.md` that asks for YAML 1.1, or for values such as `!!binary` that JSON does not have, is
  refused, and so is one with over 100 levels. Half an emoji written as an escape is read as `\ufffd`.
- A skill's name with a NUL is stored without it. TypeScript fails.
- A card that asks for a secret can be answered beside a block that the release cannot read, and one
  that changed while the secret was being sealed is tried again. TypeScript fails.
- The icon of a linked site is not the same file, and a few damaged ones are shown that TypeScript
  refuses. In a site's page, what is inside `<select>` is read as browsers do today, and what comes
  after more than 512 elements inside each other is left out.
- A bot's small picture looks the same but is not the same file. A colorful drawing can be larger, up
  to 64 pixels where TypeScript has room for 40, and comes with the picture for an open notification
  more often.
- A picture copied with marks on it looks the same but is not the same file. Near the size limit it can
  be kept in another format or scale. Colors of a photo made for print (CMYK) differ slightly, and a
  few damaged pictures are refused by only one of the two. An empty file is refused; TypeScript fails.
- The log line about a tool server left out of the list, because its row is broken, says what is wrong
  in Zod's messages instead of its codes.
- When a tool server's answer has the wrong shape, the message names the first wrong place in a few
  words instead of listing Zod's findings. For JSON that goes wrong after its first word, and for a
  failed encryption handshake, the reason is worded differently.
- Requests to tool servers do not send `Accept-Language` and `Sec-Fetch-Mode`, and do not offer
  Brotli. An event whose last line ends in a lone carriage return at the very end is still read.
- `rmcp` asks to be told of progress with every request, and asks a server for a stream of its own
  only where that began a session. A stream of answers is left after the first answer in it. One that
  ends without an answer fails at once, where TypeScript waits until the time is up. A server that
  speaks no version known here is still told that the session begins.
- What a tool server says of itself and around its answers is checked less strictly than TypeScript
  does, so some servers work that fail there. The other way around, a server that answers the first
  request with an empty text as its number is not understood.
- Opening a tool server's own event stream signs in at most once. TypeScript signs in again for as
  long as the server refuses and signing in works. At most 8 answers to the server's own requests are
  under way at once.
- Extra sign-in parameters whose names are numbers keep their place. JavaScript puts them first. An
  address with a password in it is refused without repeating the password.
- What goes wrong at the end of a sign-in, or in one for a server that is started as a command, is
  shown without any secret the sign-in holds. TypeScript hides fewer of them there.
- A sign-in to a tool server that was switched off meanwhile ends as expired. TypeScript finishes it
  if it comes back to the process that began it.
- The MCP SDK's hint on the console about tokens stored before they named their issuer is left out.
- The log does not yet tell when a tool's output schema cannot be used to check its results, because
  nothing checks them yet.
- An API's description that names its parts so often that its tools would fill the memory is refused as
  too large, and so are settings of a tool with over 100 levels. At most 1,000 findings about one are
  listed, and four descriptions are read at once.
- A tool of an API keeps an input named like something every JavaScript object has, such as
  `constructor`. What a GraphQL API says in another shape than the specification has is left out.
  TypeScript fails.
- Signing in to an app on another device does not go where the app redirects to, and an answer over
  1,000,000 bytes is refused. The token of such a sign-in is refused when anything was added to it.
- What GitHub answers in another shape than it documents is a plugin that cannot be read. TypeScript
  fails with a server error. Plugins that are being read share 256 MiB, and at most 1,000 that could
  not be previewed are left out of the list. What GitHub answers is read as UTF-8 whatever it says.
- Composio is asked without its SDK, so it gets no usage reports, npm is not asked for a newer version
  of it, and a key saved in `~/.composio` is not read. A Composio key that cannot be sent as a header
  keeps the API from starting.
- An answer of a provider of apps is refused when it sends the API elsewhere, is over 32 MiB (2 MiB
  from Pipedream and DigitalOcean) or names no session or connection it began. TypeScript takes a
  sign-in without a name at DigitalOcean for a finished one. Composio is not asked about an account
  it did not name.
- The addresses of a memory service on a member's own server are checked for every connection.
  TypeScript looks them up once and keeps to them for all requests of a check. What Serenity answers
  that is no MCP is described in fewer words, and an empty list fails at once.
- The end of a sign-in page is read only with its time zone.
- Connected chat apps are listed in one order. TypeScript puts one that was just saved last until it
  starts again. Settings that cannot be read are logged once for each call, not twice.
- Slack and Telegram are not followed when they send the API elsewhere.
- A request to connect that is taken back twice at once is taken back. TypeScript answers the second
  that there is none.
- A `PLUGIN_GITHUB_TOKEN` that cannot be sent as a header stops the start of the API.
- Work that is stopped together is told of in the order it began. TypeScript leaves that to the
  database, and with it which run a "stop" in a group answers with.
- Half of an emoji written as an escape in `openclaw.json`, or a hexadecimal number over 128 bits,
  makes the file one that cannot be read. TypeScript takes both.
- An imported agent may name a variable in `.env` like something every JavaScript object has, such
  as `toString`. TypeScript fails when keys are to be read too. A provider's name given as a list of
  one is no name, and a variable that only the settings of the other kind of home refer to is not
  mentioned.
- Deciding on a proposed tool server does not ask for its product's page, which TypeScript reads
  and does not use there. What its tools say of themselves is stored without spaces at the end.
- The pairing of a browser ends together with its owner's place in the Space, not after it. The
  computers of private chats that end with it are deleted by a worker.
- Work that lost a conflict in the database is tried again a moment later instead of at once.
- Statements of a database transaction stop when its time is up. TypeScript lets the running one
  finish first.

## Rules

- No `unsafe`, and no `unwrap`, `expect`, `panic` or unchecked indexing outside tests. Only `malloc`
  calls the C library, to have large buffers go back to the system once they are freed.
- Anything read from outside has a size limit or is streamed in fixed-size pieces.
- A spawned task has an owner: hold it in `OwnedTask`, or spawn it on the web server's `App::tasks`
  with the connection's `kill` token. `web/tests/lifecycle.rs` checks that nothing outlives its
  client. The supervisor's `App::spawn` and `App::job` are for work that must go on without its
  client, and that ends by itself. The updater tracks its updates, and stops only after them.
