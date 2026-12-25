import { text } from "../../blocks.mjs";
import { workspace } from "../../workspace.mjs";
import { DAY, NOW } from "../../world.mjs";

const { createSealedBoxKey } = await workspace("@rakazo/core/node/sealed-box");

const key = createSealedBoxKey();
const LATER = new Date(NOW + 1000 * DAY).toISOString();

const field = (type, extra = {}) => ({ name: "it", label: "It", required: false, type, ...extra });
const words = (extra) => field("text", { maxLength: 20, ...extra });
const number = (extra) => field("number", { integer: false, ...extra });
const choice = (extra) =>
  field("choice", {
    options: [
      { value: "a", label: "First" },
      { value: "", label: "Empty" },
      { value: "é", label: "" },
    ],
    ...extra,
  });
const question = (fields, extra = {}) => ({
  kind: "tool_question",
  question: { source: "Tools", message: "Which?", fields },
  status: "pending",
  expiresAt: LATER,
  publicKey: key.publicKey,
  ...extra,
});

const TIMES = [
  ...[
    "2026-02-28",
    "2026-02-29",
    "2024-02-29",
    "2026-13-01",
    "2026-00-10",
    "0000-01-01",
    " 2026-01-01",
  ],
  ...["2026-1-01", "2026-01-01\n", "2026-01-01T10:00:00Z", "２０２６-01-01"],
];
const MOMENTS = [
  ...[
    "2026-01-01T10:00Z",
    "2026-01-01t10:00:00z",
    "2026-01-01T24:00Z",
    "2026-01-01T24:00:00.000+01:00",
    "2026-01-01T24:01Z",
    "2026-01-01T24:00:01Z",
    "2026-02-29T24:00Z",
  ],
  ...["2026-01-01T10:00:60Z", "2026-01-01T10:00+07:00", "2026-01-01T10:00-23:59"],
  ...["2026-01-01T10:00+24:00", "2026-01-01T10:00+07:60", "2026-01-01T10:00+0700", "2026-01-01"],
  ...["2026-01-01 10:00Z", "2026-02-30T10:00Z", "2026-01-01T10:00", "2026-01-01T10:00:00.Z"],
  ...["2026-01-01T1:00Z", "2026-01-01T10:00+07", " 2026-01-01T10:00Z", "2026-01-01T10:00Z\n"],
];
const ADDRESSES = [
  ...["https://e.example/a b", "mailto:a", "e.example", "", "javascript:1", "http://", "http://é"],
  ...["https://[::1]:80/", "https://e.example:99999", " https://e.example ", "data:,"],
];
const EMAILS = [
  ...["a@b", "a@b@c", "@b", "a@", "a b@c", "a\u00a0@b", "é@b", "a@b\n", "a@b.example", "a\ufeff@b"],
];
const format = (name, texts) =>
  texts.map((it) => [[words({ maxLength: 40, format: name })], { it }]);

/** Every form with the values one person sent for it. */
const FORMS = [
  [[], {}],
  [[], undefined],
  [[], { extra: 1 }],
  [[words()], {}],
  [[words({ required: true })], {}],
  [[words({ required: true, label: "" })], { it: "" }],
  [[words({ minLength: 3 })], { it: "ab" }],
  [[words({ minLength: 3 })], { it: "ab😀" }],
  [[words({ maxLength: 3 })], { it: "ab😀" }],
  [[words()], { it: 3 }],
  [[words()], { it: true }],
  [[words({ default: "x" })], {}],
  ...format("email", EMAILS),
  ...format("uri", ADDRESSES),
  ...format("date", TIMES),
  ...format("date-time", MOMENTS),
  ...[0, -0, 1.5, 1e21, "1", false].map((it) => [[number()], { it }]),
  ...[1, 1.5, -2].map((it) => [[number({ integer: true, minimum: 0, maximum: 5 })], { it }]),
  ...[0, 5, 5.01, 100].map((it) => [[number({ minimum: 0.5, maximum: 5 })], { it }]),
  ...[true, false, "true", 1].map((it) => [[field("boolean", { required: true })], { it }]),
  ...["a", "", "é", "First", 1].map((it) => [[choice()], { it }]),
  [[choice({ required: true })], { it: "" }],
  [
    ["b", "10", "a", "2", "__proto__", "toString"].map((name) => words({ name, label: "" })),
    { a: "1", b: "2", 10: "3", 2: "4", toString: "5" },
  ],
  [[words({ name: "toString", required: true })], {}],
  [[words({ name: "__proto__" })], JSON.parse('{"__proto__":"x"}')],
  [[words(), words({ label: "Twice" })], { it: "same" }],
];

/** Cards and runs that take no answer, or take one in their own way. */
const CARDS = {
  declined: [question([]), {}, "decline"],
  values: [question([words()]), { it: "said" }, "decline"],
  accepted: [question([], { status: "accepted" })],
  held: [question([words()], { sealedValues: "old" }), { it: "new" }],
  refused: [question([], { status: "declined" })],
  late: [question([], { expiresAt: new Date(NOW - 1000 * DAY).toISOString() })],
  never: [question([], { expiresAt: "soon" })],
  day: [question([], { expiresAt: LATER.slice(0, 10) })],
  short: [question([], { publicKey: "short" })],
  odd: [question([], { publicKey: "-".repeat(43) })],
  torn: [{ kind: "tool_question", status: "pending" }],
  more: [[text("Before"), question([], { extra: { kept: 1 } }), text("After"), "lost", { no: 1 }]],
  two: [[question([]), question([words()], { status: "declined" })]],
  none: [[text("Nothing asked")]],
  list: [{ kind: "text" }, {}, "accept", { whole: true }],
  person: [question([]), {}, "accept", { role: "user" }],
  loose: [question([]), {}, "accept", { runId: null }],
  nobody: [question([]), {}, "accept", { botId: null }],
  ended: [question([]), {}, "accept", { run: "ended" }],
  others: [question([]), {}, "accept", { run: "others" }],
  sealed: [question([words()]), { it: "kept secret" }, "accept", { sealed: true }],
};
const named = (name) => `tool-questions-${name}`;
const MESSAGES = Object.entries({
  ...Object.fromEntries(
    FORMS.map(([fields, values], index) => [`form-${index}`, [question(fields), values]]),
  ),
  ...CARDS,
});

export async function seed(world) {
  await world.bot(named("bot"), "ann");
  await world.thread(named("chat"), named("bot"));
  await world.bot(named("shared"), "bob");
  await world.thread(named("shared-chat"), named("shared"));
  await world.run(named("run"), named("bot"), named("chat"), "ann", { status: "running" });
  await world.run(named("ended"), named("bot"), named("chat"), "ann", { status: "completed" });
  await world.run(named("others"), named("bot"), named("chat"), "bob", { status: "running" });
  for (const [seq, [name, [blocks, , , extra = {}]]] of MESSAGES.entries()) {
    const { run = "run", whole, sealed, ...columns } = extra;
    const id = named(name);
    await world.insert("messages", {
      id: world.id(id),
      threadId: world.id(named("chat")),
      seq,
      role: "bot",
      botId: world.id(named("bot")),
      runId: world.id(named(run)),
      blocks: JSON.stringify(whole || Array.isArray(blocks) ? blocks : [blocks]),
      ...columns,
    });
    if (sealed) await world.seal([["message", id, ["blocks"]]]);
  }
}

const answer = (name, values, action = "accept", extra = {}) => ({
  call: "threads/answerToolQuestion",
  as: extra.as ?? "ann",
  input: (world) => ({
    botId: world.id(named(extra.bot ?? "bot")),
    messageId: world.id(named(name)),
    action,
    ...(values && { values }),
  }),
});

/** What the waiting calls read: their boxes, opened. */
async function open(world) {
  const { rows } = await world.owner.query(
    `SELECT message."id", block->>'sealedValues' AS sealed FROM "messages" AS message,
      LATERAL jsonb_path_query(message."blocks", '$[*] ? (exists(@.sealedValues))') AS block
      WHERE message."threadId" = $1 ORDER BY message."seq"`,
    [world.id(named("chat"))],
  );
  world.opened = rows.map(({ id, sealed }) => [id, key.open(sealed) ?? "closed"]);
}

export const steps = [
  answer("form-0", {}, "accept", { as: "bob" }),
  answer("form-0", {}, "accept", { bot: "shared" }),
  answer("missing", {}),
  ...MESSAGES.map(([name, [, values, action]]) => answer(name, values, action)),
  // A question takes one answer.
  answer("form-0", {}),
  { ...answer("declined", {}, "decline"), before: open },
];

export const requests = (world) => world.opened;
export const tables = ["threads"];
export const queries = {
  // How many words a box splits into is chance.
  messages: `SELECT jsonb_build_object('id', message."id", 'searchTokens', CASE WHEN message."blocks"::text LIKE '%"accepted"%' THEN NULL ELSE message."searchTokens" END,
      'blocks', regexp_replace(message."blocks"::text, '"sealedValues": "[^"]{50,}"', '"sealedValues": "sealed"', 'g')) AS row
    FROM "messages" AS message JOIN "threads" AS thread ON thread."id" = message."threadId"
    WHERE thread."spaceId" LIKE $1`,
  events: `SELECT to_jsonb(event) - 'id' - 'createdAt' AS row FROM "events" AS event WHERE "threadId" LIKE $1`,
};
