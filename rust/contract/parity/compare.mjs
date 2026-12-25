// Sends made-up inputs and outputs of every procedure through Zod and oRPC and through the Rust
// contract, and prints every difference in what they read, refuse and say.
//
//   cargo build -p rakazo-contract --example contract
//   npx tsx rust/contract/parity/compare.mjs rust/target/debug [rounds] [seed]
import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";

const [built, rounds = "12", seed = String(Date.now() % 1e9)] = process.argv.slice(2);
if (!built) throw new Error("name cargo's target folder");
const root = new URL("../../../", import.meta.url);
const from = (folder) => createRequire(new URL(`${folder}/package.json`, root));
const contracts = `${root.href}packages/contracts/src/`;
const { appContract } = await import(`${contracts}index.ts`);
const { rustShapes } = await import(`${contracts}rust-contract-shapes.ts`);
const net = await import(`${contracts}clients/network-host.ts`);
const { getEventIteratorSchemaDetails } = await import(
  from("packages/contracts").resolve("@orpc/contract")
);
const orpc = from("packages/contracts").resolve("@orpc/contract");
const { StandardRPCJsonSerializer, StandardRPCSerializer } = await import(
  createRequire(orpc).resolve("@orpc/client/standard")
);
const serializer = new StandardRPCSerializer(new StandardRPCJsonSerializer());

let state = Number(seed);
/** A number below `limit`, the same for the same seed. */
function pick(limit) {
  state = (state + 0x6d2b79f5) | 0;
  let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
  mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
  return Math.floor((((mixed ^ (mixed >>> 14)) >>> 0) / 2 ** 32) * limit);
}
const one = (items) => items[pick(items.length)];
const chance = (percent) => pick(100) < percent;

const UUID = "3f2504e0-4f89-41d3-9a0c-0305e82c3301";
const URLS = [
  ..."https://example.com|https://example.com/|https://www.Example.com:443/a?b=c#d|http://example.com/|https://user:pass@example.com/|https://example.com:8443/|http://192.168.1.5:3000/|http://192.168.1.5|http://localhost:3000|https://169.254.169.254/|http://metadata.google.internal|https://[::1]/|http://[fd00:ec2::254]/|https://exa mple.com|https://münchen.de/ü|https://example.com/#|https://example.com/?|ftp://example.com/|mailto:a@example.com|https:example.com|HTTPS://EXAMPLE.COM/A B|https://example.com/x#|http://10.0.0.1/|http://8.8.8.8/|http://nas.local/|https://a.b.c.example.co.uk/path/../x".split(
    "|",
  ),
  " https://example.com/\n",
  "https://exa\tmple.com/",
];
const TEXTS = [
  ...URLS,
  ..."a|abc|Hello world|  padded  |a@example.com|A.B@Example.COM|bad@|user+tag@mail.example.org|example.com|example|a.b.example.com|*.example.com|localhost|metadata.goog|foo.internal|EXAMPLE.com:443|.example.com/|http://example.com:80/x|example.com:8080|127.0.0.1|10.0.0.1:99999|[::1]:80|2024-02-29|2023-02-29|2026-01-31|2026-02-01|2026-01-01T00:00:00Z|2026-01-01T00:00:00.000Z|2026-01-01T05:30:00.123456+05:30|2026-01-15T10:00:00Z|2026-02-10T00:00:00-08:00|2027-01-01T00:00:00.5Z|2026-01-01T00:00Z|Europe/Berlin|europe/berlin|America/New_York|UTC|GMT|Etc/GMT+5|+02:00|EST5EDT|US/Pacific|Mars/Base|Asia/Calcutta|abuse|rakazo-bot|admin.x|mybot|admins|my-bot|SKILL.md|skill.md|notes/readme.md|../x.md|a/./b|a//b.md|/abs.md|C:x.md|a\\b.md|openclaw.json|x/.env|grok-bot-export.json|constructor|toString|__proto__|host|Host|Cookie|X-Api-Key|proxy-auth|sec-fetch|x-forwarded-for|authorization| Authorization |#abc|#A1B2C3|#a1b2c3::shape_4|#a1b2c3::wear_mail.none.dj|#a1b2c3::wear_mail.none|#a1b2c3::wear_mail.none.dj.x|data:image/png;base64,AAAA|data:image/png;base64,AA=A|4242424242424242|4242 4242-4242 4242|4242424242424241|1234|012|avatar-designer:x|template:x|x:y|github|openai-compatible|openai|service_search|skill_create|brief_updates|1.2.3|2.0.0-beta.1|1.2.3+0a1b2c3d|/settings|/app/x|/APP|/%61pp|/a%2f/b|//x|/a b|/x/%2e%2e/rpc|/novnc?x|/health#a|/%zz|/a%20b|/%2561pp|/ok/path?q=1|response_type=code|?prompt=consent&access_type=offline|??state=1|a=1&scope=x|LD_PRELOAD|PATH|MY_TOKEN|my-token|rakazo_x|9X|sk-12345678|short|app:x|mcp:x|capability:|0|1|-1|3.5|true|null|{}|[]|en-US|line\nbreak|tab\there|a\u0000b|a\u0007b|\u2028x\u2029|\u200bzero|\ufeffbom|é|ß|İstanbul|ΑΣ|😀|😀😀😀|\u00ad|--|_|A|z9-a|a_b.c:d-e|..|a..b|x.y"
    .replaceAll("\\n", "\n")
    .replaceAll("\\t", "\t")
    .split("|"),
  "",
  " ",
  UUID,
  UUID.toUpperCase(),
  "00000000-0000-0000-0000-000000000000",
  `mac-v1:${UUID}`,
  `rkpa_${"aB3_-".repeat(9).slice(0, 43)}`,
  `sha256:${"ab12".repeat(16)}`,
  `c${"k3j9".repeat(6)}`,
  ...[20, 32, 40, 64, 128].map((length) => "0123456789abcdef".repeat(32).slice(0, length)),
  ...[60, 100, 255, 1000].map((length) => "x".repeat(length)),
  'connection-tool:{"connectionId":"c1","connectionRevision":1,"path":"a","connectionName":"b"}',
  'connection-tool:{"connectionId":"c1","path":["a"],"connectionName":"b"}',
  "connection-tool:{",
  "connection-tool:null",
  "JBSW Y3DP-ehpk3pxp",
  "JBSWY3DPEHPK3PXPJBSWY3DPEE======",
  "JBSWY3DPEHPK3PXPJBSWY3DPEE=",
  "JBSWY3DPEHPK3PXPJ",
  "otpauth://totp/a:b?secret=JBSWY3DPEHPK3PXP&digits=8&period=60&algorithm=SHA256",
  "OTPAUTH://TOTP/a?SECRET=jbswy3dpehpk3pxp&secret=x&Digits=0x6",
  "otpauth://totp/a?secret=JBSWY3DPEHPK3PXP&digits=7",
  "otpauth://hotp/a?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp/a",
];

const LIMITS = new Map();
/** What a schema's own checks make interesting: texts it takes, and numbers and sizes at its limits. */
function limits(schema) {
  if (LIMITS.has(schema)) return LIMITS.get(schema);
  const sizes = [];
  for (const check of schema._zod.def.checks ?? []) {
    const def = check._zod.def;
    for (const limit of [def.minimum, def.maximum, def.length, def.value])
      if (typeof limit === "number") sizes.push(limit);
  }
  const found = { sizes, texts: [] };
  if (schema._zod.def.type === "string") {
    found.texts = TEXTS.filter((text) => accepts(schema, text));
    for (const size of sizes)
      if (size > 0 && size <= 300_000 && accepts(schema, "x".repeat(size)))
        found.texts.push("x".repeat(size));
  }
  LIMITS.set(schema, found);
  return found;
}
function accepts(schema, value) {
  try {
    return schema.safeParse(value).success;
  } catch {
    return false;
  }
}

const odd = () =>
  one([
    () => undefined,
    () => null,
    () => true,
    () => false,
    () => 0,
    () => -1,
    () => 1.5,
    () => 2 ** 53,
    () => -(2 ** 53) - 2,
    () => 1e21,
    () => Number.NaN,
    () => "",
    () => one(TEXTS),
    () => [],
    () => [one(TEXTS)],
    () => ({}),
    () => ({ [one(TEXTS)]: one(TEXTS), length: pick(4) }),
    () => new Date(1767225600000 + pick(1e9)),
    () => 12n,
  ])();

/**
 * A value for a schema. `wild` is how many percent of the parts are something else. With a `way`,
 * the value leads to the last schema of it, and only that part is wild.
 */
function make(schema, wild, depth = 0, way = undefined) {
  if (way?.at(-1) === schema) return make(schema, wild, depth);
  const usual = way ? 0 : wild;
  if (chance(usual)) return odd();
  const { def } = schema._zod;
  const next = way?.[way.indexOf(schema) + 1];
  const inner = (part) =>
    make(part, part === next ? wild : usual, depth + 1, part === next ? way : undefined);
  switch (def.type) {
    case "string": {
      const { texts, sizes } = limits(schema);
      if (sizes.length && chance(usual)) {
        const size = Math.min(one(sizes), 120_000) + pick(3) - 1;
        return one(["x", "é", "😀", " "]).repeat(Math.max(0, size));
      }
      return texts.length && !chance(usual * 2) ? one(texts) : one(TEXTS);
    }
    case "number": {
      const { sizes } = limits(schema);
      if (!sizes.length) return one([0, 1, 2, 7, 1000, 3.25]);
      if (chance(usual * 2)) return one(sizes) + pick(3) - 1;
      const low = Math.min(...sizes);
      const high = sizes.length > 1 ? Math.max(...sizes) : low + 100;
      return Math.floor(low + pick(1000) * ((high - low) / 1000));
    }
    case "boolean":
      return chance(50);
    case "null":
      return null;
    case "any":
    case "unknown":
      return one([
        () => one(TEXTS),
        () => pick(100),
        () => new URL("https://example.com/x"),
        () => (chance(10) ? "é".repeat(20_000) : "é"),
        () => {
          let deep = 1;
          for (let more = one([3, 6, 7, 40]); more > 0; more--)
            deep = chance(50) ? [deep] : { deep };
          return deep;
        },
        () => null,
        () => ({ b: { c: [1, { d: one(TEXTS) }] }, 2: true, 1: 0.1 }),
        () => ({ marks: [{ data: Array(3).fill({}) }], data: [] }),
      ])();
    case "never":
      return undefined;
    case "void":
      return undefined;
    case "object": {
      const value = {};
      for (const [key, part] of Object.entries(def.shape)) {
        const optional = part._zod.optin !== undefined;
        if (part !== next && (optional ? chance(depth > 5 ? 90 : 45) : chance(usual))) continue;
        value[key] = inner(part);
      }
      if (chance(usual)) value[one(TEXTS)] = odd();
      if (chance(usual))
        Object.defineProperty(value, "__proto__", {
          value: 1,
          enumerable: true,
          configurable: true,
          writable: true,
        });
      return value;
    }
    case "array": {
      const { sizes } = limits(schema);
      const low = sizes.length > 1 ? Math.min(...sizes) : 0;
      let size = low + pick(depth > 4 ? 2 : 4);
      if (next) size = Math.max(size, 1);
      if (sizes.length && chance(usual))
        size = Math.max(0, Math.min(one(sizes), 600) + pick(3) - 1);
      const items = Array.from({ length: size }, () => inner(def.element));
      return items.length && chance(8) ? [...items, items[0]] : items;
    }
    case "tuple":
      return def.items.map(inner);
    case "record": {
      const keys = def.keyType._zod.values;
      const names = keys
        ? [...keys]
        : Array.from({ length: pick(4) + (next ? 1 : 0) }, () => inner(def.keyType));
      if (!keys && chance(usual)) {
        const more = Array.from(
          { length: one([9, 11, 25, 33, 51, 61, 101, 501]) },
          (_, at) => `k${at}`,
        );
        const value = make(def.valueType, 0, depth + 1);
        return Object.fromEntries([...names, ...more].map((name) => [String(name), value]));
      }
      const taken = names.filter(
        (name) => ["string", "number"].includes(typeof name) && !chance(def.partial ? 40 : wild),
      );
      return Object.fromEntries(taken.map((name) => [name, inner(def.valueType)]));
    }
    case "enum":
      return one(Object.values(def.entries));
    case "literal":
      return one(def.values);
    case "union":
      return inner(def.options.includes(next) ? next : one(def.options));
    case "intersection": {
      const [left, right] = [inner(def.left), inner(def.right)];
      return left && right && typeof left === "object" && typeof right === "object"
        ? { ...left, ...right }
        : left;
    }
    case "optional":
      return !next && chance(20) ? undefined : inner(def.innerType);
    case "nullable":
      return !next && chance(20) ? null : inner(def.innerType);
    case "nonoptional":
    case "default":
      return inner(def.innerType);
    case "pipe":
      return inner(def.in);
    case "lazy":
      return depth > 8 ? {} : inner(schema._zod.innerType);
    case "transform":
      return one(TEXTS);
    case "template_literal":
      return chance(usual * 2) ? one(TEXTS) : `mac-v1:${UUID}`;
  }
  throw new Error(`Unknown schema ${def.type}`);
}

// How often each rule written as code passed and refused, to show what the cases never reached.
const reached = new Map();
const watched = new Set();
const targets = [];
function watch(schema, where, root, above = []) {
  if (!schema?._zod || watched.has(schema)) return;
  watched.add(schema);
  const way = [...above, schema];
  const { def } = schema._zod;
  for (const check of def.checks ?? []) {
    const inner = check._zod;
    if (inner.def.check !== "custom" || watched.has(check)) continue;
    watched.add(check);
    targets.push({ ...root, way });
    const run = inner.check;
    const count = { passed: 0, refused: 0 };
    reached.set(`${where} ${String(inner.def.fn ?? "superRefine").slice(0, 60)}`, count);
    inner.check = (payload) => {
      const before = payload.issues.length;
      run(payload);
      count[payload.issues.length > before ? "refused" : "passed"] += 1;
    };
  }
  const parts = [
    def.element,
    def.innerType,
    def.in,
    def.out,
    def.left,
    def.right,
    def.keyType,
    def.valueType,
    def.catchall,
    ...(def.options ?? []),
    ...(Array.isArray(def.items) ? def.items : []),
  ];
  if (def.type === "lazy") parts.push(schema._zod.innerType);
  for (const part of parts) watch(part, where, root, way);
  for (const [key, part] of Object.entries(def.shape ?? {}))
    watch(part, `${where}.${key}`, root, way);
}

const schemas = [];
function addSchema(side, path, schema) {
  schemas.push([side, path, schema]);
  watch(schema, `${side} ${path}`, { side, path, schema });
}
for (const [name, schema] of Object.entries(rustShapes)) addSchema("shape", name, schema);
(function list(router, path) {
  const contract = router["~orpc"];
  if (!contract) {
    for (const [key, value] of Object.entries(router)) list(value, [...path, key]);
    return;
  }
  const add = (side, schema) => {
    if (!schema) return;
    if (!schema._zod) return add("event", getEventIteratorSchemaDetails(schema).yields);
    addSchema(side, path.join("/"), schema);
  };
  add("input", contract.inputSchema);
  add("output", contract.outputSchema);
})(appContract, []);

function read(body) {
  try {
    return { value: serializer.deserialize(body === "" ? undefined : JSON.parse(body)) };
  } catch {
    return { malformed: true };
  }
}
async function typescript(schema, body) {
  const { value, malformed } = read(body);
  if (malformed) return "malformed";
  let result;
  try {
    result = await schema["~standard"].validate(value);
  } catch (error) {
    return `threw ${error.message}`;
  }
  if (!result.issues) return JSON.stringify(serializer.serialize(result.value));
  const issues = result.issues.map(({ message, path }) => ({ message, path }));
  return `refused ${JSON.stringify(serializer.serialize({ issues }))}`;
}

const cases = [];
function add(side, path, schema, make) {
  try {
    cases.push([side, path, JSON.stringify(serializer.serialize(make())), schema]);
  } catch {
    // Not every made-up value can be sent, such as half an emoji cut by a limit.
  }
}
for (let round = 0; round < Number(rounds); round++) {
  const wild = [0, 0, 2, 5, 15][round % 5];
  for (const [side, path, schema] of schemas) add(side, path, schema, () => make(schema, wild));
  for (const { side, path, schema, way } of targets)
    add(side, path, schema, () => make(schema, one([0, 5, 12, 30]), 0, way));
}
// Bodies no client sends.
const [side, path, schema] =
  schemas.find(([side, path]) => side === "input" && path === "threads/send") ?? schemas[0];
for (const body of [
  "",
  "{",
  "null",
  "5",
  '"x"',
  "[]",
  "{}",
  '{"json":null,"meta":5}',
  '{"json":{},"meta":"x"}',
  '{"json":null,"meta":[[3]]}',
  '{"json":1,"meta":[[3]]}',
  '{"json":{"text":null},"meta":[[3,"text"]]}',
  '{"json":{},"meta":[[3,"text"]]}',
  '{"json":{"text":"1"},"meta":[[9,"text"],[0,"text"]]}',
  '{"json":{"text":"x"},"meta":[[0,"text"]]}',
  '{"json":{"text":"nope"},"meta":[[4,"text"]]}',
  '{"json":{"text":"/a/b"},"meta":[[5,"text"]]}',
  '{"json":{"text":"/a/gi"},"meta":[[5,"text"]]}',
  '{"json":{"artifactIds":[null]},"meta":[[2,"artifactIds",0]]}',
  '{"json":{"artifactIds":[null]},"meta":[[2,"artifactIds","0"]]}',
  '{"json":{"artifactIds":[null]},"meta":[[2,"artifactIds","00"]]}',
  '{"json":{"a":[1]},"meta":[[7,"a"]]}',
  '{"json":{"a":[[1,2]]},"meta":[[7,"a"]]}',
  '{"json":{"text":"a","text":"b","2":1,"1":2}}',
  '{"json":{"text":"a\\ud83d"}}',
  '{"json":{},"meta":[null]}',
  '{"json":{},"meta":[5,"x",[]]}',
])
  cases.push([side, path, body, schema]);

// Sizes that made-up values hardly ever reach.
const files = (count, length) =>
  Array.from({ length: count }, (_, at) => ({ path: `${at}.md`, content: "é".repeat(length) }));
const record = (count) => Object.fromEntries(files(count, 1).map((_, at) => [`X_${at}`, "a"]));
const chart = (rows) => ({
  kind: "chart",
  name: "a",
  spec: { data: Array(2_000).fill({}), marks: [{ data: Array(2_000).fill({}) }, 1] },
  data: Array(rows).fill({}),
});
for (const [wanted, name, value] of [
  ["input", "bots/importMany", { agents: [{ files: files(251, 1) }, { files: files(250, 1) }] }],
  ["input", "bots/importMany", { agents: [{ files: files(41, 99_000) }] }],
  ["input", "bots/importCreate", { files: files(41, 100_000) }],
  ["input", "bots/importCreate", { files: files(1, 100_001) }],
  ["input", "agentSkills/update", { file: { path: "a.md", content: "é".repeat(50_001) } }],
  ["input", "threads/send", { meetingTranscript: "&".repeat(99_990) }],
  [
    "input",
    "threads/send",
    { text: "x".repeat(60_000), replyQuotes: [{ comment: "y".repeat(40_000) }] },
  ],
  ["input", "mcp/servers/create", { transport: "stdio", env: record(33), files: record(9) }],
  [
    "input",
    "bots/importPreview",
    { skillFiles: Object.fromEntries(files(501, 1).map(({ path }) => [path, []])) },
  ],
  ["input", "voice/connect", { provider: "openai-compatible", baseUrl: " " }],
  ["input", "routines/update", { crons: [], watch: null, subscriptions: [] }],
  [
    "input",
    "routines/update",
    {
      crons: [],
      watch: null,
      webhookEnabled: false,
      githubEnabled: false,
      messageProvider: null,
      emailSenders: null,
    },
  ],
  ["output", "bootstrap", { thread: { messages: [{ blocks: [chart(1_000), chart(1_001)] }] } }],
  [
    "output",
    "bootstrap",
    {
      thread: {
        messages: [
          {
            blocks: [
              {
                kind: "ask",
                outgoingDraft: {
                  values: { kind: "email", to: "a@example.com", subject: " ", body: "" },
                },
              },
            ],
          },
        ],
      },
    },
  ],
  [
    "output",
    "bootstrap",
    { routines: [{ watch: { mcpEvent: { arguments: { a: "é".repeat(8_190) } } } }] },
  ],
  [
    "output",
    "bootstrap",
    { routines: [{ watch: { mcpEvent: { arguments: { a: "é".repeat(8_170) } } } }] },
  ],
  ["output", "vault/reveal", { card: { number: "4242 4242-4242 4242" } }],
  ["output", "vault/reveal", { card: { number: "4242424242424241" } }],
  ["output", "pageReviews/get", { readerState: { a: "é".repeat(32_768) } }],
  ["output", "pageReviews/get", { readerState: { a: "é".repeat(32_763) } }],
  ...[undefined, "run"].flatMap((runId) =>
    [{ thinking: true }, { thinking: 5 }, { other: 1 }, null].map((activity) => [
      "event",
      "threads/subscribe",
      { type: "thread.meta", runId, payload: { activity } },
    ]),
  ),
]) {
  const [side, path, schema] = schemas.find(([side, path]) => side === wanted && path === name);
  /** The value with everything else a schema asks for. */
  const filled = (schema, value) => {
    const { def } = schema._zod;
    if (def.type === "object" && value && typeof value === "object") {
      const given = Object.entries(value).map(([key, part]) => [key, filled(def.shape[key], part)]);
      return { ...make(schema, 0, 9), ...Object.fromEntries(given) };
    }
    if (def.type === "array") return value.map((item) => filled(def.element, item));
    if (def.type === "union") {
      const fits = ({ _zod: { def } }) =>
        Object.entries(value).every(([key, part]) => {
          const values = def.shape?.[key]?._zod.values;
          return def.shape && key in def.shape && (!values || values.has(part));
        });
      return filled(def.options.find(fits), value);
    }
    if (def.type === "pipe") return filled(def.in, value);
    return def.innerType ? filled(def.innerType, value) : value;
  };
  add(side, path, schema, () => filled(schema, value));
}

const HOSTS = [
  ..."localhost|LOCALHOST.|a.localhost|a.localhost.|nas.local|x.internal|x.internal.|example.com|metadata.goog.|metadata.google.internal|0.0.0.0|10.1.2.3|100.64.0.1|100.128.0.1|100.100.100.200|127.0.0.1|127.1|0127.0.0.1|169.254.169.254|169.254.170.2|172.16.0.1|172.32.0.1|192.0.0.1|192.0.2.1|192.88.99.1|192.168.0.1|198.18.0.1|198.20.0.1|224.0.0.1|255.255.255.255|256.1.1.1|8.8.8.8|::|::1|[::1]|[::1%lo0]|fe80::1%en0|fe80::1%|fec0::1|fc00::1|fd00:ec2::254|ff02::1|::ffff:127.0.0.1|::ffff:8.8.8.8|::ffff:a9fe:a9fe|::ffff:a9fe:a9fe%x!|::7f00:1|::808:808|64:ff9b::7f00:1|64:ff9b::808:808|64:ff9b:1::1|100::1|100:0:0:1::|2001::1|2001:200::1|2001:db8::1|3fff:fff::1|3fff:1000::|2002:7f00:1::|2002:808:808::|2606:4700::1111|1:2:3:4:5:6:7::|1:2:3:4:5:6:7:8::|1:2:3:4:5:6:1.2.3.4|1::2::3|12345::|::1.2.3|::1.2.3.04|[1.2.3.4]|1.2.3.4.|".split(
    "|",
  ),
  ...Array.from({ length: 1500 }, () => Array.from({ length: 4 }, () => pick(256)).join(".")),
  ...Array.from({ length: 1500 }, () =>
    Array.from({ length: 1 + pick(8) }, () =>
      one(["0", "", "ffff", "fe80", "2001", pick(65536).toString(16)]),
    ).join(":"),
  ),
];
const hosts = (host) =>
  JSON.stringify([
    net.normalizeHost(host),
    net.ipVersion(host),
    ...[
      net.isLoopbackAddress,
      net.isLinkLocalAddress,
      net.isNonPublicAddress,
      net.isDocumentationAddress,
      net.isPrivateNetworkAddress,
      net.isLocalhostOrLoopbackIp,
      net.isLoopbackHost,
      net.isPrivateNetworkHost,
      net.isInternalHostname,
      net.isCloudMetadataHost,
      net.isBlockedHostname,
    ].map((is) => is(host)),
    net.secureHttpOrigin(`http://${host}/`),
  ]);
for (const host of HOSTS) cases.push(["hosts", "", host]);

// The two sides carry their own list of time zones, and the Rust one must not know more either.
const OLD_ZONES =
  "ACT AET AGT ART AST BET BST CAT CNT CST CTT EAT ECT IET IST JST MIT NET NST PLT PNT PRT PST SST VST CET CST6CDT Cuba EET EST EST5EDT Egypt GB HST MET MST PRC ROC UCT W-SU WET Zulu pst SystemV/AST4 SystemV/AST4ADT SystemV/CST6 SystemV/CST6CDT SystemV/EST5 SystemV/EST5EDT SystemV/HST10 SystemV/MST7 SystemV/MST7MDT SystemV/PST8 SystemV/PST8PDT SystemV/YST9 SystemV/YST9YDT US/Pacific-New Canada/East-Saskatchewan Asia/Hanoi America/Nuuk Asia/Kolkata Europe/Kyiv Factory localtime posixrules GMT0 GMT+0 GMT-0 GMT+1 Etc/GMT0 Etc/GMT+12 Etc/GMT+14 Etc/GMT-14 +05 -0800 Etc/Unknown".split(
    " ",
  );
const zones = (names) =>
  names
    .split(" ")
    .filter(
      (name) =>
        !/^[+-]/.test(name) &&
        accepts(
          { safeParse: () => ({ success: new Intl.DateTimeFormat("en", { timeZone: name }) }) },
          name,
        ),
    )
    .join(" ");
cases.push(["zones", "", [...Intl.supportedValuesOf("timeZone"), ...OLD_ZONES].join(" ")]);

const expected = [];
for (const [side, , body, schema] of cases)
  expected.push(
    side === "hosts"
      ? hosts(body)
      : side === "zones"
        ? zones(body)
        : await typescript(schema, body),
  );
const lines = cases.map(([side, path, body]) => JSON.stringify([side, path, body])).join("\n");
const { stdout, status } = spawnSync(`${built}/examples/contract`, {
  input: lines,
  maxBuffer: 2 ** 31 - 1,
  stdio: ["pipe", "pipe", "inherit"],
});
if (status !== 0) throw new Error(`the Rust side ended with ${status}`);
const answers = stdout.toString().split("\n");

let different = 0;
const kinds = { read: 0, refused: 0, malformed: 0, threw: 0 };
/** The part around the first difference. */
const cut = (text, at = 0) =>
  `${at > 200 ? "…" : ""}${text.slice(Math.max(0, at - 200), at + 400)}`;
for (const [index, [side, path, body]] of cases.entries()) {
  const kind = /^(refused|malformed|threw)/.exec(expected[index])?.[0] ?? "read";
  kinds[kind] += 1;
  // A rule that throws ends as a server error; the Rust side refuses the value instead.
  if (kind === "threw" && answers[index].startsWith("refused")) continue;
  if (answers[index] === expected[index]) continue;
  // V8 finds a date in almost any text, so a refused date may or may not also be out of order.
  const dates = [answers[index], expected[index]].map((answer) =>
    answer.replace(/,?\{"message":"(The end must|Calendar range must|Invalid input",)[^}]*\}/g, ""),
  );
  if (dates[0] === dates[1] && dates[0].includes("Invalid ISO datetime")) continue;
  different += 1;
  const [rust, typescript] = [answers[index] ?? "nothing", expected[index]];
  const at = [...typescript].findIndex((character, at) => character !== rust[at]);
  if (different <= 15)
    console.log(
      `DIFFERENT ${side} ${path}\n  sent       ${cut(body)}\n  rust       ${cut(rust, at)}\n  typescript ${cut(typescript, at)}`,
    );
}
const never = (what) => [...reached].filter(([, count]) => !count[what]).map(([name]) => name);
for (const what of ["passed", "refused"])
  if (never(what).length)
    console.log(`rules that never ${what}: ${never(what).length}\n  ${never(what).join("\n  ")}`);
console.log(
  `seed ${seed}: ${cases.length} cases (${JSON.stringify(kinds)}), ${different} different`,
);
process.exit(different ? 1 : 0);
