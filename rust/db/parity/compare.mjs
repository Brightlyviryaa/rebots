// Runs the TypeScript database layer and the Rust one against the same migrated database and
// prints every difference: what each opens of the other's, what it stores, sees and refuses.
//
//   cargo build -p rakazo-db --example parity
//   DATABASE_URL=… DATABASE_MIGRATION_URL=… npx tsx rust/db/parity/compare.mjs rust/target/debug
//
// Use a database made for this: it adds rows and removes the key of queued messages.
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { createRequire } from "node:module";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

process.env.ENCRYPTION_KEY = "parity-fixture-encryption-key-0123456789";
process.env.ENCRYPTION_MASTER_KEYS = `now:${"ab".repeat(32)},before:${"cd".repeat(32)}`;
process.env.CONTENT_ENCRYPTION = "on";
const source = new URL("../../../packages/db/src/", import.meta.url).href;
const db = await import(`${source}index.ts`);
const { ENCRYPTED_MODELS, contentEncryptionOf } = await import(
  `${source}encryption/content-encryption.ts`
);
const content = await import(`${source}encryption/content-crypto.ts`);
const { rlsBypassKey, runAsSystem, runAsTenant, runAsSystemInTransaction } = await import(
  `${source}database/row-security.ts`
);
const { isDatabaseUnavailable } = await import(`${source}database/client.ts`);
const { storedText } = await import(`${source}database/text-sanitization.ts`);
const { assertLeaseHeld, heldLeases, withLease } = await import(`${source}database/leases.ts`);
const access = await import(`${source}database/database-access.ts`);

const { DATABASE_URL: url, DATABASE_MIGRATION_URL: ownerUrl } = process.env;
const built = process.argv[2];
if (!url || !ownerUrl || !built)
  throw new Error("set DATABASE_URL and DATABASE_MIGRATION_URL, and name cargo's target folder");

let checks = 0;
let different = 0;
const shown = (value) => JSON.stringify(value)?.slice(0, 600);
function same(name, rust, typescript) {
  checks += 1;
  const [one, two] = [JSON.stringify(sorted(rust)), JSON.stringify(sorted(typescript))];
  if (one === two) return;
  different += 1;
  console.log(`DIFFERENT ${name}\n  rust       ${shown(rust)}\n  typescript ${shown(typescript)}`);
}
function sorted(value) {
  if (Array.isArray(value)) return value.map(sorted);
  if (value && typeof value === "object")
    return Object.fromEntries(
      Object.keys(value)
        .sort()
        .map((key) => [key, sorted(value[key])]),
    );
  return value ?? null;
}

// The Rust side.
const child = spawn(`${built}/examples/parity`, { stdio: ["pipe", "pipe", "inherit"] });
process.on("exit", () => child.kill("SIGKILL"));
const waiting = new Map();
createInterface({ input: child.stdout }).on("line", (line) => {
  const answer = JSON.parse(line);
  if (!waiting.has(answer.id)) return console.log(`rust log: ${line}`);
  waiting.get(answer.id)(answer);
  waiting.delete(answer.id);
});
child.on("exit", (code) => {
  if (waiting.size) {
    console.log(`the Rust side ended with ${code}`);
    process.exit(1);
  }
});
let sent = 0;
function rust(op, request = {}) {
  const id = ++sent;
  return new Promise((done) => {
    waiting.set(id, ({ value, error }) => done(error ? { error } : value));
    child.stdin.write(`${JSON.stringify({ id, op, db: "main", ...request })}\n`);
  });
}
const caught = async (work) => {
  try {
    return await work();
  } catch (error) {
    return { error: { name: error.name, message: error.message } };
  }
};

const main = db.createDb(url, { encryptContent: true });
const off = db.createDb(url, { encryptContent: false });
const owner = db.createDb(ownerUrl, { encryptContent: true });
await rust("connect", { url, encrypt: true });
await rust("connect", { db: "off", url, encrypt: false });
const handle = contentEncryptionOf(main.prisma);
const plain = contentEncryptionOf(off.prisma);
const asOwner = (sql, values = []) => owner.pool.query(sql, values);
const system = (work) => runAsSystem("parity", work);

const run = randomBytes(5).toString("hex");
const id = (name) => `${name}-${run}`;
async function world(name) {
  const own = {
    userId: id(`user-${name}`),
    spaceId: id(`space-${name}`),
    botId: id(`bot-${name}`),
    threadId: id(`thread-${name}`),
  };
  const organizationId = id(`org-${name}`);
  await system(async () => {
    const { prisma } = main;
    await prisma.user.create({
      data: { id: own.userId, name, email: `${own.userId}@example.test`, emailVerified: false },
    });
    await prisma.organization.create({
      data: { id: organizationId, name, slug: organizationId, createdAt: new Date() },
    });
    await prisma.space.create({ data: { id: own.spaceId, organizationId, name } });
    const { userId, spaceId } = own;
    await prisma.bot.create({ data: { id: own.botId, spaceId, userId, name, color: "ink" } });
    await prisma.thread.create({
      data: { id: own.threadId, spaceId, userId, botId: own.botId },
    });
  });
  return own;
}
const [a, b] = await Promise.all([world("a"), world("b")]);
const tenant = { space: a.spaceId, user: a.userId };

// Pure functions.
const step = 0x8000;
await Promise.all(
  Array.from({ length: 0x110000 / step }, async (_, index) => {
    const [from, to] = [index * step, (index + 1) * step];
    let lines = "";
    for (let point = from; point < to; point += 1) {
      if (point >= 0xd800 && point < 0xe000) continue;
      const terms = content.searchTerms(`a${String.fromCodePoint(point)}b`).join("|");
      if (terms !== "a|b")
        lines += `${point.toString(16)} ${terms} ${/\p{Script=Han}[^|]|[^|]\p{Script=Han}/u.test(terms)}\n`;
    }
    const own = await rust("letters", { from, to });
    const [mine, theirs] = [new Set(own.split("\n")), new Set(lines.split("\n"))];
    same(
      `search terms of ${from.toString(16)}`,
      [...mine].filter((line) => !theirs.has(line)),
      [...theirs].filter((line) => !mine.has(line)),
    );
  }),
);
const ODD = ["a\0b", "\ud800x", "x\udc00", "\u202eevil\u2066", "e\u0301", "🙂", "", "\u200bz"];
for (const value of ODD) {
  same(`stored ${shown(value)}`, await rust("stored", { value }), storedText(value));
  const name = await rust("stored", { value, name: true });
  same(`stored name ${shown(value)}`, name, storedText(value, "name"));
}
for (const value of ["rkz1:a:b", "rkz1::b", "rkz1:a", "rkz2:a:b", " rkz1:a:b", "rkz1:é:"])
  same(`key of ${value}`, await rust("key_id", { value }), content.ciphertextKeyId(value));
for (const password of ["p", "p@ss w%rd", "é🙂", ""])
  same(
    `bypass key of ${password}`,
    await rust("bypass", { password }),
    rlsBypassKey(`postgres://u:${encodeURIComponent(password)}@h/d`),
  );

// Connection strings, and the variables that fill in what they leave out.
const { Client } = createRequire(`${source}index.ts`)("pg");
const roots = fileURLToPath(new URL("../generated/content-models.json", import.meta.url));
const filled_in = {
  PGUSER: "eu",
  PGPASSWORD: "ep",
  PGHOST: "eh",
  PGPORT: "7000",
  PGDATABASE: "ed",
};
const CONNECTIONS = [
  ["postgres://u:p@h:6543/d"],
  ["postgresql://u:p@h/d?schema=public&connection_limit=5"],
  ["postgres://u@h/d"],
  ["postgres://u:p@h"],
  ["postgres://u:p@h/"],
  ["postgres://u:p@/d?host=/var/run/postgresql"],
  ["postgres://u:p@/d"],
  ["postgres://u:p@%2Fvar%2Frun%2Fpostgresql/d"],
  ["postgres://u:p@[::1]:5433/d"],
  ["postgres://u:p@h/d%20b"],
  ["postgres://u:p%40%3A%2F%25@h/d"],
  ["postgres://u:p w@h/d"],
  ["postgres://u:50%off@h/d"],
  ["postgres://u:a%zz%20b@h/d"],
  ["postgres://u:a%2@h/d"],
  ["postgres://us%C3%A9r:p%C3%A9@h/d"],
  ["postgres://u:p\u00e9@h/d"],
  ["postgres://u:p@h/d?user=q&password=r&port=1234"],
  ["postgres://u:p@h/d?application_name=app"],
  ["postgres://u:p@h/d", { PGAPPNAME: "env" }],
  ["postgres://u:p@h/d?options=-c%20work_mem%3D4MB"],
  ["postgres://u:p@h/d", { PGOPTIONS: "-c work_mem=4MB" }],
  ["postgres://@/", filled_in],
  ["postgres://u:p@h:1/d", filled_in],
  ["postgres:///d", filled_in],
  ["postgres://h/d", filled_in],
  ...["disable", "prefer", "require", "verify-ca", "verify-full", "no-verify", "other"].flatMap(
    (mode) => [
      [`postgres://u:p@h/d?sslmode=${mode}`],
      [`postgres://u:p@h/d?sslmode=${mode}&uselibpqcompat=true`],
      [`postgres://u:p@h/d?sslmode=${mode}&sslrootcert=${roots}`],
      [`postgres://u:p@h/d?sslmode=${mode}&sslrootcert=${roots}&uselibpqcompat=true`],
      [`postgres://u:p@h/d?sslmode=${mode}&sslnegotiation=direct`],
      ["postgres://u:p@h/d", { PGSSLMODE: mode }],
      ["postgres://u:p@h/d?sslmode=disable", { PGSSLMODE: mode }],
      ["postgres://u:p@h/d?sslnegotiation=direct", { PGSSLMODE: mode }],
      ["postgres://u:p@h/d", { PGSSLMODE: mode, PGSSLNEGOTIATION: "direct" }],
    ],
  ),
  ...["true", "1", "0", "false", "no-verify", "", "yes"].map((ssl) => [
    `postgres://u:p@h/d?ssl=${ssl}`,
  ]),
  ["postgres://u:p@h/d?ssl=0&sslnegotiation=direct"],
  ["postgres://u:p@h/d?sslnegotiation=other"],
  ["postgres://u:p@h/d?sslmode=require&sslrootcert=/nowhere"],
  ["postgres://u:p@h:x/d"],
  ["postgres://u:p@h:99999/d"],
];
process.removeAllListeners("warning");
for (const [string, env = {}] of CONNECTIONS) {
  const kept = { ...process.env };
  for (const name of Object.keys(process.env)) if (name.startsWith("PG")) delete process.env[name];
  Object.assign(process.env, env);
  let theirs = "refused";
  try {
    const own = new Client({ connectionString: string }).connectionParameters;
    const ssl = own.ssl && {
      trusted: own.ssl.rejectUnauthorized !== false,
      named: own.ssl.rejectUnauthorized !== false && !own.ssl.checkServerIdentity,
      roots: own.ssl.ca ?? null,
      direct: own.sslnegotiation === "direct",
    };
    theirs = {
      host: own.host,
      port: own.port,
      user: own.user,
      password: own.password ?? null,
      database: own.database,
      options: own.options || null,
      name: own.application_name ?? null,
      bypass: rlsBypassKey(string),
      tls: ssl || null,
    };
  } catch {
    // Refused, for a reason in other words.
  }
  process.env = kept;
  same(
    `connection ${string} ${shown(env)}`,
    await rust("connection", { url: string, env }),
    theirs,
  );
}

// What each scope sees.
const text = (sql, ...params) => ({ sql, params });
const classified = (error) => {
  let code;
  const look = (value, depth = 0) => {
    if (!value || typeof value !== "object" || depth > 6) return;
    for (const key of ["originalCode", "code"])
      if (/^[0-9A-Z]{5}$/.test(value[key] ?? "") && !/^P2\d{3}$/.test(value[key]))
        code ??= value[key];
    for (const key of ["cause", "meta", "driverAdapterError"]) look(value[key], depth + 1);
  };
  look(error);
  return { code: code ?? null, unavailable: isDatabaseUnavailable(error) };
};
const texts = (client, { sql, params = [] }) =>
  client
    .$queryRawUnsafe(sql, ...params)
    .then((rows) => rows.map((row) => Object.values(row)[0] ?? null));
async function rows(name, scope, query) {
  const work = () => texts(main.prisma, query);
  const theirs = await (scope
    ? runAsTenant({ spaceId: scope.space, userId: scope.user }, work)
    : system(work)
  ).catch((error) => ({ refused: classified(error) }));
  const own = await rust("rows", { ...scope, ...query });
  if (own.refused) own.refused = { code: own.refused.code, unavailable: own.refused.unavailable };
  same(name, own, theirs);
  return own;
}
const both = text(
  `SELECT id FROM threads WHERE id IN ($1, $2) ORDER BY id`,
  a.threadId,
  b.threadId,
);
same("a tenant sees its own thread", await rows("own rows", tenant, both), [a.threadId]);
same("the system sees both", (await rows("all rows", undefined, both)).length, 2);
await rows("another user in the Space", { space: a.spaceId, user: b.userId }, both);
await rows("nobody", { space: "", user: "" }, both);
await rows("settings of a tenant", tenant, {
  sql: `SELECT concat_ws('|', current_setting('app.space_id'), current_setting('app.user_id'),
    current_setting('app.rls_bypass'), current_setting('app.rls_bypass_key'),
    current_setting('app.vault_access_version'))`,
});
await rows("settings of the system", undefined, {
  sql: `SELECT concat_ws('|', current_setting('app.space_id'), current_setting('app.user_id'),
    current_setting('app.rls_bypass'), current_setting('app.rls_bypass_key'),
    current_setting('app.vault_access_version'))`,
});
const thread = (threadId, own) => ({
  sql: `INSERT INTO threads (id, "spaceId", "userId", "helperBotId") VALUES ($1, $2, $3, $4) RETURNING id`,
  params: [threadId, own.spaceId, own.userId, own.botId],
});
await rows("a duplicate", undefined, thread(a.threadId, a));
await rows("a row of nobody", undefined, thread(id("none"), { ...a, spaceId: "none" }));
await rows("a row of another tenant", tenant, thread(id("foreign"), b));
await rows("a wrong statement", tenant, { sql: "SELECT nothing FROM nowhere" });
await rows("a missing value", tenant, { sql: `INSERT INTO threads (id) VALUES ('x')` });
await rows("a statement cut off", tenant, {
  sql: "SELECT pg_terminate_backend(pg_backend_pid())::text",
});
await rows("the next statement", tenant, both);

// Transactions.
async function transaction(name, request) {
  const options = {
    timeout: request.budget ?? 5_000,
    ...(request.serializable && { isolationLevel: "Serializable" }),
  };
  const rolledBack = new Error("roll back");
  const answers = [];
  const theirs = await runAsTenant({ spaceId: tenant.space, userId: tenant.user }, () =>
    main.prisma.$transaction(async (tx) => {
      for (const own of request.steps)
        if (own.sleep) await new Promise((done) => setTimeout(done, own.sleep));
        else if (own.system)
          answers.push(await runAsSystemInTransaction(tx, "parity", () => texts(tx, own)));
        else answers.push(await texts(tx, own));
      if (request.roll_back) throw rolledBack;
      return answers;
    }, options),
  ).catch((error) => {
    if (error === rolledBack) return answers;
    return error.code === "P2028" ? "expired" : { refused: classified(error) };
  });
  const own = await rust("transaction", { ...tenant, ...request });
  if (own.error) throw new Error(`${name}: ${own.error.message}`);
  if (own.refused) own.refused = { code: own.refused.code, unavailable: own.refused.unavailable };
  const expired = own.refused && own.refused.code === null && !own.refused.unavailable;
  same(name, expired ? "expired" : own, theirs);
}
await transaction("a system step", { steps: [both, { ...both, system: true }, both] });
for (const roll_back of [true, false]) {
  // Both sides insert the same row, so the first has to have left nothing behind.
  const steps = [thread(id("rolled-back"), a)];
  if (roll_back) await transaction("a transaction rolled back", { roll_back, steps });
}
const left = text("SELECT id FROM threads WHERE id = $1", id("rolled-back"));
same("nothing is left of it", await rows("after rolling back", tenant, left), []);
await transaction("a refused step", { steps: [{ sql: "SELECT 1/0" }, both] });
await transaction("a transaction that stalls", {
  budget: 300,
  steps: [both, { sleep: 600 }, both],
});
await transaction("a slow statement", {
  budget: 300,
  steps: [{ sql: "SELECT pg_sleep(1)::text" }],
});
await transaction("isolation", {
  serializable: true,
  steps: [{ sql: "SELECT current_setting('transaction_isolation')" }],
});

// Sealed content. Every encrypted table, both ways.
const parents = {
  memory_revisions: id("document"),
  member_memory_revisions: id("member-document"),
  external_messages: id("conversation"),
};
await system(async () => {
  await asOwner(
    `INSERT INTO memory_documents (id, "spaceId", "userId", scope, path, content, "updatedAt")
     VALUES ($1, $2, $3, 'user', 'parity.md', '', now())`,
    [parents.memory_revisions, a.spaceId, a.userId],
  );
  await asOwner(
    `INSERT INTO member_memory_documents (id, "spaceId", "botId", "memberUserId", path, content, "updatedAt")
     VALUES ($1, $2, $3, $4, 'parity.md', '', now())`,
    [parents.member_memory_revisions, a.spaceId, a.botId, a.userId],
  );
  await asOwner(
    `INSERT INTO external_conversations (id, provider, "workspaceId", "externalKey", "conversationId", "spaceId", "botId", "userId", "updatedAt")
     VALUES ($1, 'slack', $1, $1, $1, $2, $3, $4, now())`,
    [parents.external_messages, a.spaceId, a.botId, a.userId],
  );
  // Without this key, queued messages and chat text stay plain.
  await asOwner(`DELETE FROM space_keys WHERE "spaceId" = 'system:messaging_outbound'`);
});
const BLOCKS = [
  {
    kind: "text",
    text: "Grüße 今天天气 \u{20000}\u{20001} <b>&amp;</b> \u0001 🙂",
    big: 1e21,
    n: 1.5,
  },
  { kind: "file", artifactId: "f1", name: "Q3 report.pdf", status: null, peerInline: true },
  { kind: "steps", steps: [{ label: "Searching", note: "weather" }], channelId: { not: "scalar" } },
  7,
  null,
  [],
];
const JSONS = [BLOCKS, [], { state: "done", streaming: false, text: "x" }, "text", 0, null];
const TEXTS = ["plain words", "", "rkz1:looks:sealed", "x".repeat(5_000)];
const model = (table) =>
  Object.keys(ENCRYPTED_MODELS).find((name) => ENCRYPTED_MODELS[name].table === table);
function* filled(table) {
  const spec = ENCRYPTED_MODELS[model(table)];
  for (let index = 0; index < JSONS.length; index += 1) {
    const row = {
      id: id(`${table}-${index}`),
      ...a,
      documentId: parents[table],
      externalConversationId: parents[table],
      routineId: "r1",
      collectionId: "c1",
      ...(table === "messaging_outbound" && {
        idempotencyKey: `key"${index}`,
        kind: "text",
        identityId: index % 2 ? "i1" : null,
        threadId: "provider/thread é",
      }),
    };
    for (const [column, field] of Object.entries(spec.fields))
      row[column] = field.plainKeys ? JSONS[index] : TEXTS[index % TEXTS.length];
    yield JSON.parse(JSON.stringify(row));
  }
}
// Ciphertext is never the same twice, so only its form and key are compared.
const masked = (value) =>
  JSON.parse(
    JSON.stringify(value).replace(
      /rkz1:([a-z0-9-]+):[\w-]{38,}/g,
      (all, key) => `<${key} ${all.length}>`,
    ),
  );
async function sealed(phase) {
  for (const { table } of Object.values(ENCRYPTED_MODELS))
    for (const row of filled(table)) {
      const name = `${phase} ${row.id.replace(`-${run}`, "")}`;
      for (const [mode, vault] of [
        ["main", handle],
        ["off", plain],
      ]) {
        const own = await rust("seal", { db: mode, table, row });
        const theirs = await system(() => vault.sealRow(model(table), structuredClone(row)));
        // Prisma takes the list wrapped.
        if (theirs.searchTokens) theirs.searchTokens = theirs.searchTokens.set;
        // Without encryption `sealRow` leaves it to `create` to keep text from looking sealed.
        const whole = mode === "main" || table === "messaging_outbound";
        if (whole) same(`${name} ${mode}`, masked(own), masked(theirs));
        const [opened] = await system(() => handle.openRows(model(table), [structuredClone(own)]));
        same(
          `${name} ${mode} read by the other`,
          await rust("open", { table, row: whole ? theirs : own }),
          opened,
        );
      }
    }
}
await sealed("before the queue has a key");
await system(() => handle.ring.current("system:messaging_outbound"));
await rust("connect", { url, encrypt: true });
await rust("connect", { db: "off", url, encrypt: false });
await sealed("sealed");

// Content that was moved or changed.
const row = { id: id("moved"), ...a, blocks: BLOCKS };
const own = await rust("seal", { table: "messages", row });
const altered = {
  "another row": { ...own, id: "other" },
  "another thread of the Space": { ...own, threadId: id("rolled-back"), spaceId: a.spaceId },
  "another Space": { ...own, threadId: b.threadId, spaceId: b.spaceId },
  "an unknown key": { ...own, blocks: [{ $sealed: "rkz1:unknown:AAAA" }] },
  "short ciphertext": { ...own, blocks: [{ $sealed: `${own.blocks[0].$sealed.slice(0, 40)}` }] },
};
await system(() => asOwner(thread(id("rolled-back"), a).sql, thread(id("rolled-back"), a).params));
for (const [name, moved] of Object.entries(altered)) {
  // Both know a row's Space from its parent here, unlike in a request that read it.
  const theirs = await system(() =>
    caught(async () => (await handle.openRows("Message", [structuredClone(moved)]))[0]),
  );
  same(
    `opening ${name}`,
    await rust("open", { table: "messages", row: { ...moved, spaceId: undefined } }),
    theirs,
  );
}

// Real rows, written by one and read by the other.
const messageId = id("message");
await system(() =>
  main.prisma.message.create({
    data: { id: messageId, threadId: a.threadId, seq: 1, role: "user", blocks: BLOCKS },
  }),
);
const stored = async (message) => {
  const [json] = await rust("rows", {
    ...tenant,
    ...text(`SELECT to_jsonb(messages)::text FROM messages WHERE id = $1`, message),
  });
  return JSON.parse(json);
};
const read = await rust("open", { table: "messages", row: await stored(messageId) });
same("a message Prisma wrote", read.blocks, BLOCKS);
const ours = await rust("seal", {
  table: "messages",
  row: { id: id("ours"), ...a, blocks: BLOCKS },
});
await rust("rows", {
  ...tenant,
  ...text(
    `INSERT INTO messages (id, "threadId", seq, role, blocks, "searchTokens")
     VALUES ($1, $2, 2, 'user', $3::text::jsonb, $4::text::int4[]) RETURNING id`,
    ours.id,
    a.threadId,
    JSON.stringify(ours.blocks),
    `{${ours.searchTokens}}`,
  ),
});
const found = await runAsTenant({ spaceId: a.spaceId, userId: a.userId }, () =>
  main.prisma.message.findUnique({ where: { id: ours.id } }),
);
same("a message Rust wrote", BLOCKS, found?.blocks);
await system(() => off.prisma.message.update({ where: { id: messageId }, data: { blocks: [] } }));
const emptied = await rust("seal", {
  db: "off",
  update: true,
  table: "messages",
  row: { ...row, blocks: [] },
});
same("rewritten without encryption", emptied.searchTokens, (await stored(messageId)).searchTokens);

// Search, also after a rotation the other side has not heard of.
const QUERIES = ["weather report", "今天 天气", "q3 REPO", "a", "", "\u{20000}\u{20001} grüße"];
async function searches(phase) {
  for (const query of QUERIES)
    for (const domain of ["word", "prefix", "han-pair"])
      same(
        `${phase} search ${query} ${domain}`,
        await rust("tokens", { space: a.spaceId, query, domain }),
        await system(() => handle.messageSearchTokens(a.spaceId, query, domain)),
      );
}
await searches("one key");
await system(() => handle.ring.rotate(a.spaceId));
await searches("rotated by TypeScript");
same("rotated by Rust", await rust("rotate", { space: a.spaceId }), 3);
await searches("rotated by Rust");
same(
  "a sealed message after rotations",
  (await rust("open", { table: "messages", row: own })).blocks,
  BLOCKS,
);
same("keys of no Space", await rust("tokens", { space: "none", query: "a b", domain: "word" }), []);

// Files.
for (const size of [0, 1, 65_535, 65_536, 65_537, 200_000]) {
  const file = id(`file-${size}`);
  const bytes = randomBytes(size);
  const pieces = async function* (whole, piece) {
    for (let at = 0; at < whole.length; at += piece) yield whole.subarray(at, at + piece);
  };
  const open = (whole) =>
    caught(async () => {
      const parts = [];
      const keyFor = (key) => system(() => handle.ring.byId(key));
      const plain = content.openArtifact(keyFor, file, pieces(whole, 9_999));
      for await (const part of plain) parts.push(part);
      return Buffer.concat(parts).toString("hex");
    });
  const theirs = [];
  const key = await system(() => handle.ring.current(b.spaceId));
  for await (const part of content.sealArtifact(key, file, pieces(bytes, 10_000)))
    theirs.push(part);
  const whole = Buffer.concat(theirs);
  const request = { file, space: b.spaceId, pieces: 7_777 };
  const rusts = await rust("artifact", { ...request, bytes: bytes.toString("hex") });
  same(
    `a file of ${size} sealed by Rust`,
    bytes.toString("hex"),
    await open(Buffer.from(rusts, "hex")),
  );
  same(`the length of a file of ${size}`, rusts.length / 2, whole.length);
  const broken = {
    whole,
    "cut by one": whole.subarray(0, -1),
    "cut in the header": whole.subarray(0, 12),
    "cut after a segment": whole.subarray(0, 5 + 1 + whole[5] + 8 + 65_552),
    "with more after it": Buffer.concat([whole, Buffer.from("x")]),
    "with a changed byte": Buffer.from(
      whole.map((byte, at) => (at === whole.length - 1 ? byte ^ 1 : byte)),
    ),
    "that is not sealed": Buffer.alloc(500, 1),
  };
  for (const [name, bytes] of Object.entries(broken))
    same(
      `a file of ${size} ${name}`,
      await rust("artifact", { ...request, open: true, bytes: bytes.toString("hex") }),
      await open(bytes),
    );
}

// Leases.
const lease = (what, more = {}) => rust("lease", { do: what, key: id("lease"), ...more });
const take = (work, ttlMs = 5_000) =>
  system(() => caught(() => withLease(main.prisma, id("lease"), { ttlMs }, work)));
const first = await lease("take", { ttl: 1_000 });
await new Promise((done) => setTimeout(done, 1_800));
same("a lease Rust renews", await lease("held"), true);
same("a lease Rust holds", await take(async () => "ran"), {
  error: { name: "LeaseHeldError", message: `Another process holds the lease on ${id("lease")}` },
});
const held = await system(() => heldLeases(main.prisma, [id("lease")]));
same("a lease TypeScript sees", held.size, 1);
await lease("release");
await take(async ({ fence }) => {
  same("the next fence is higher", fence > first, true);
  const refused = await lease("take", { ttl: 1_000 });
  same("a lease TypeScript holds", refused.error?.name, "LeaseHeldError");
  same("a write with the old fence", (await lease("write", { fence: first })).error, {
    name: "LeaseLostError",
    message: `Lost the lease on ${id("lease")}`,
  });
  same("a write with the current fence", await lease("write", { fence }), true);
});
const last = await lease("take", { ttl: 1_000 });
await system(() =>
  main.prisma.$transaction((tx) => assertLeaseHeld(tx, { key: id("lease"), fence: last })),
);
await system(() => asOwner(`DELETE FROM leases WHERE key = $1`, [id("lease")]));
same("a lease taken away", await lease("lost"), true);
await lease("release");

// What processes check when they start.
const status = await system(() => access.describeRowSecurity(main.prisma));
const zone = await system(() => access.timeZoneWarning(main.prisma));
const reason = status.reason ?? null;
same("row security", await rust("startup"), [
  status.role,
  reason,
  status.systemBlocked ?? false,
  access.rowSecurityWarning(status) ?? null,
  zone ?? null,
]);
await rust("connect", { db: "owner", url: ownerUrl, encrypt: true });
const exempt = await system(() => access.describeRowSecurity(owner.prisma));
same("row security of the owner", (await rust("startup", { db: "owner" })).slice(0, 4), [
  exempt.role,
  exempt.reason ?? null,
  exempt.systemBlocked ?? false,
  access.rowSecurityWarning(exempt) ?? null,
]);
same(
  "master keys",
  await rust("unreadable"),
  await system(() => handle.ring.unreadableMasterKeys()),
);

// Two transactions that wait for each other: one is refused as a conflict.
const lock = (threadId) => ({
  ...text(`SELECT id FROM threads WHERE id = $1 FOR UPDATE`, threadId),
});
const crossed = await Promise.all(
  [
    [a.threadId, b.threadId],
    [b.threadId, a.threadId],
  ].map(([one, two]) => rust("transaction", { steps: [lock(one), { sleep: 300 }, lock(two)] })),
);
same("a deadlock", crossed.map(({ refused }) => refused).filter(Boolean), [
  { code: "40P01", unavailable: false, conflict: true, unique: false, foreign: false },
]);
await Promise.all(["main", "off", "owner"].map((name) => rust("close", { db: name })));
const closed = await rust("rows", both);
same("a closed database", closed.refused?.code ?? null, null);
await Promise.all([main, off, owner].map((own) => own.prisma.$disconnect()));
console.log(`${checks} checks, ${different} different`);
process.exit(different ? 1 : 0);
