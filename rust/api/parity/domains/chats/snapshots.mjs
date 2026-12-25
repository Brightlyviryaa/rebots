import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { ask, file, text } from "../../blocks.mjs";
import { DAY, NOW } from "../../world.mjs";

const providers = new URL("../../../generated/providers.json", import.meta.url);
const KINDS = [...Object.keys(JSON.parse(readFileSync(providers)).computers), "vanished"];
/** Chats whose runs, computers and events are drawn, each from its own number. */
const DRAWN = 160;
const SEED = 7;
const GROUPS = Math.ceil(DRAWN / 8);

/** The same draws for the same number, whatever else is drawn. */
function dice(number) {
  let state = (number * 2_654_435_761 + SEED * 97) >>> 0;
  const next = () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
    mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
    return ((mixed ^ (mixed >>> 14)) >>> 0) / 2 ** 32;
  };
  const upTo = (count) => Math.floor(next() * count);
  const pick = (all) => all[upTo(all.length)];
  const often = (share) => next() < share;
  return { upTo, pick, often, some: (share, value) => (often(share) ? value() : null) };
}

const PARTS = [
  "Hello",
  " world",
  ".",
  "!”) ",
  "",
  "\n\n",
  "Done.",
  " I’ll check (now).) ",
  "😀",
  "? '",
  " …",
  "2.5",
  "\u00a0",
];
const TOOLS = [
  "web_search",
  "web_search",
  "browser_open",
  "ask_user",
  "  _ ",
  "",
  "ÉCOLE_x",
  "𐐨_foo",
  "ß_x",
  "İSTANBUL_ΑΣ",
  5,
  null,
  true,
  { a: 1 },
  [1, [2, null], {}],
];

function progress(roll) {
  const words = () => Array.from({ length: roll.upTo(4) }, () => roll.pick(PARTS)).join("");
  const flags = {
    ...(roll.often(0.2) ? { shown: roll.pick([true, "yes"]) } : {}),
    ...(roll.often(0.1) ? { reset: roll.pick([true, 1]) } : {}),
  };
  switch (roll.upTo(8)) {
    case 0:
      return { thinkingDelta: words(), ...flags };
    case 1:
      return { text: words(), ...flags };
    case 2:
      return {
        activity: true,
        ...(roll.often(0.7) ? { text: words() } : { delta: words() }),
        ...(roll.often(0.3) ? { modelRetry: true } : {}),
        ...(roll.often(0.4)
          ? { quotaRetryAt: roll.pick([NOW, NOW, NOW, 0, 1.5, 9e15, "soon"]) }
          : {}),
        ...flags,
      };
    case 3:
      return { text: roll.pick([5, null, ["a", 1], false]), ...flags };
    default:
      return { delta: words(), ...flags };
  }
}

function event(roll) {
  switch (roll.upTo(12)) {
    case 0:
      return ["thread.subagent", helper(roll)];
    case 1:
      return ["thread.subagent", helper(roll)];
    case 2:
    case 3:
    case 4:
      return ["agent.tool.called", { name: roll.pick(TOOLS) }];
    case 5:
      return roll.often(0.5)
        ? [roll.pick(["run.started", "run.started", "run.waiting_input"]), {}]
        : ["computer.takeover.requested", {}];
    case 6:
      return roll.pick([
        ["agent.tool.completed", { name: "web_search" }],
        ["thread.progress", "odd"],
        ["thread.progress", [1]],
        ["thread.meta", {}],
      ]);
    default:
      return ["thread.progress", progress(roll)];
  }
}

const helper = (roll) => ({
  agentId: roll.pick(["one", "two", "three", 4, null]),
  name: roll.pick(["Scout", "Writer", 7]),
  task: roll.pick(["Look", ["a", "b"], undefined]),
  status: roll.pick(["running", "running", "completed", "failed", "odd"]),
  progress: roll.pick([undefined, "Half way", "", 0, 50]),
  result: roll.pick([undefined, "Found", { a: 1 }]),
});

const ERRORS = [
  null,
  "",
  "  It broke  ",
  "x".repeat(900),
  `500: ${JSON.stringify({ error: { message: "y".repeat(500) } })}`,
  JSON.stringify({
    modelFallbackVersion: 1,
    primaryError: `429: ${"z".repeat(400)}`,
    backups: [{ provider: "openai", model: "m", reason: "w".repeat(400) }],
  }),
];

/** A computer in some state, with the marks its last saves left. */
function computer(world, name, bot, roll, extra = {}) {
  const kind = roll.pick(KINDS);
  const reference = roll.pick([null, "", "machine-1"]);
  const revision = roll.pick(["empty", "r-1"]);
  const savedAt = roll.pick([null, new Date(NOW - DAY)]);
  const storage = roll.pick([null, "s-1"]);
  const generation = roll.upTo(3);
  const disk = createHash("sha256")
    .update(JSON.stringify([kind, reference]))
    .digest("hex");
  const selected = { bytes: roll.pick([0, 5_000]), files: 12 };
  const limit = {
    limit: roll.pick(["files", "bytes"]),
    ...(roll.often(0.7) ? { selected } : {}),
    maxBytes: 4_000,
    maxFiles: roll.pick([10, 100]),
    generation: roll.pick([generation, generation, generation - 1]),
    ...(roll.often(0.7) ? { disk: roll.pick([disk, disk, "other"]) } : {}),
    revision: roll.pick([revision, revision, revision, "r-0"]),
    savedAt: savedAt?.getTime() ?? null,
    diskUsedBytes: null,
    attemptedAt: NOW,
    retryAt: NOW,
  };
  if (limit.selected && roll.often(0.5))
    limit.selected.groups = [{ kind: "git", files: 3, bytes: 90 }];
  const inventory = {
    verifiedAt: "2026-01-02T03:04:05.000Z",
    files: 3,
    bytes: 100,
    largestFileBytes: 60,
    revision: roll.pick(["s-1", "s-1", "s-0"]),
  };
  const lease = roll.often(0.5);
  return world.insert("computers", {
    id: world.id(name),
    spaceId: world.id("home"),
    userId: world.id(roll.pick(["ann", "bob"])),
    scope: roll.pick(["team", "dedicated"]),
    scopeKey: `bot:${world.id(name)}`,
    homeKey: world.id(`home-${name}`),
    kind,
    state: roll.pick([
      "stopped",
      "booting",
      "running",
      "running",
      "suspending",
      "suspended",
      "suspended",
      "quarantined",
      "error",
      "odd",
    ]),
    providerRef: reference,
    controlHolder: roll.pick(["none", "bot", "user", "user"]),
    controlBotId: roll.pick([null, world.id(bot), world.id("snapshots-0")]),
    controlUserId: roll.pick([null, world.id("ann"), world.id("bob")]),
    controlLeaseId: lease ? "lease-1" : null,
    homeRevision: revision,
    homeRevisionAt: savedAt,
    homeStorageRevision: storage,
    homeInventory: roll.pick([null, inventory, inventory, { files: "many" }, "null", "false"]),
    homeSaveLimit: roll.pick([null, limit, limit, limit, { limit: "files" }, "null"]),
    screenGeneration: generation,
    maintenanceId: roll.pick([null, null, null, "", "update-1"]),
    diskUsedBytes: roll.pick([null, 0, 50, 89, 90, 95, 100]),
    diskFreeBytes: roll.pick([null, 0, 10, 5]),
    diskDismissedPercent: roll.pick([null, null, 90, 100]),
    updatedAt: new Date(NOW),
    ...extra,
  });
}

const ACTIVE = ["queued", "leased", "running", "running", "waiting_input", "waiting_takeover"];
const ENDED = ["failed", "failed", "completed", "cancelled"];
const TRIGGERS = ["user", "user", "user", "routine", "bot_message", "tickets", "helper_result"];

/** Fills a chat: a few messages, runs that ended, runs that go on and what those did. */
async function chat(world, name, thread, bots, roll, extra = {}) {
  const id = world.id(name);
  const at = (minutes) => new Date(NOW - DAY + minutes * 60_000);
  const messages = [];
  const say = (role, blocks, more = {}) => {
    const seq = messages.length;
    messages.push(`${id}-${seq}`);
    return world.insert("messages", {
      id: `${id}-${seq}`,
      threadId: world.id(thread),
      seq,
      role,
      blocks: JSON.stringify(blocks),
      createdAt: at(seq),
      ...more,
    });
  };
  const by = (person) => ({ authorUserId: world.id(person) });
  for (let count = roll.upTo(3); count >= 0; count -= 1) {
    await say("user", [text("Please")], by(roll.pick(["ann", "ann", "bob"])));
    await say("bot", [text("Working on it")], { botId: world.id(roll.pick(bots)) });
  }
  const runs = [];
  const events = [];
  const happened = (run, type, payload) =>
    events.push({
      id: `${id}-event-${events.length}`,
      spaceId: world.id("home"),
      threadId: world.id(thread),
      botId: run.bot,
      seq: events.length,
      type,
      payload,
      runId: run.id,
      createdAt: at(events.length).toISOString(),
    });
  const start = async (status, more = {}) => {
    const run = `${name}-run-${runs.length}`;
    const bot = roll.pick(bots);
    const created = at(runs.length * 7 + roll.upTo(5));
    const ended = ENDED.includes(status);
    await world.run(run, bot, thread, roll.pick(["ann", "ann", "ann", "bob"]), {
      status,
      trigger: roll.pick(TRIGGERS),
      createdAt: created,
      updatedAt: at(roll.upTo(60)),
      startedAt: roll.some(0.6, () => created),
      completedAt: ended ? roll.some(0.7, () => at(roll.upTo(60))) : null,
      modelProvider: roll.some(0.5, () => "openai"),
      modelId: roll.some(0.5, () => "gpt-6-luna"),
      error: roll.pick(ERRORS),
      sourceMessageId: roll.some(0.8, () => roll.pick(messages.slice(-4))),
      ...more,
    });
    runs.push({ id: world.id(run), bot: world.id(bot), status, trigger: more.trigger });
    return runs.at(-1);
  };
  for (let count = roll.upTo(4); count > 0; count -= 1) {
    const run = await start(roll.pick(ENDED), {
      routineId: roll.some(0.2, () => world.id("snapshots-routine")),
    });
    if (run.status === "failed" && roll.often(0.8))
      happened(run, "run.failed", roll.pick([{ retryable: true }, { retryable: true }, {}]));
  }
  if (extra.idle) return;
  const active = [];
  for (let count = roll.upTo(3); count > 0; count -= 1)
    active.push(
      await start(roll.pick(ACTIVE), {
        routineId: roll.some(0.3, () => world.id("snapshots-routine")),
        retryOfRunId: roll.some(0.1, () => `${id}-retried-${count}`),
      }),
    );
  if (active.length)
    for (let count = roll.upTo(40); count > 0; count -= 1)
      happened(roll.pick(active), ...event(roll));
  if (roll.often(0.3))
    await say(
      "bot",
      [{ kind: "subagent", agentId: "one", name: "Scout", task: "Look", status: "completed" }],
      { botId: world.id(bots[0]), runId: active[0]?.id ?? null },
    );
  await world.owner.query(
    `INSERT INTO "events" SELECT * FROM jsonb_populate_recordset(NULL::"events", $1)`,
    [JSON.stringify(events)],
  );
}

const question = (status) => ({
  kind: "tool_question",
  question: { source: "Tools", message: "Which?", fields: [] },
  status,
  expiresAt: "2027-01-01T00:00:00.000Z",
  publicKey: "key",
});

export async function seed(world) {
  await world.bot("snapshots-other", "ann");
  await world.thread("snapshots-other-chat", "snapshots-other");
  await world.insert("routines", {
    id: world.id("snapshots-routine"),
    spaceId: world.id("home"),
    botId: world.id("snapshots-other"),
    userId: world.id("ann"),
    name: "Every morning",
    prompt: "Hello",
    crons: ["0 9 * * *"],
    timezone: "UTC",
    updatedAt: new Date(NOW),
  });
  for (let index = 0; index < DRAWN; index += 1) {
    const roll = dice(index);
    const name = `snapshots-${index}`;
    const has = roll.often(0.85);
    if (has) await computer(world, `${name}-computer`, name, roll);
    await world.bot(name, "ann", "home", has ? { computerId: world.id(`${name}-computer`) } : {});
    await world.thread(`${name}-chat`, name);
    await chat(world, name, `${name}-chat`, [name], roll);
    if (has && roll.often(0.5))
      await world.insert("computer_execution_leases", {
        id: world.id(`${name}-lease`),
        computerId: world.id(`${name}-computer`),
        botId: world.id(name),
        runId: world.id(`${name}-run-${roll.upTo(6)}`),
        expiresAt: new Date(NOW + roll.pick([-DAY, DAY])),
        updatedAt: new Date(NOW),
      });
  }
  for (let index = 0; index < GROUPS; index += 1) {
    const roll = dice(10_000 + index);
    const name = `snapshots-group-${index}`;
    const bots = [`snapshots-${index}`, `snapshots-${index + 1}`];
    await world.insert("chat_groups", {
      id: world.id(name),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      name: `Group ${index}`,
      updatedAt: new Date(NOW),
    });
    await world.insert("threads", {
      id: world.id(`${name}-chat`),
      spaceId: world.id("home"),
      groupId: world.id(name),
      userId: world.id("ann"),
    });
    for (const [place, bot] of bots.entries())
      await world.insert("chat_group_members", {
        id: world.id(`${name}-${place}`),
        groupId: world.id(name),
        botId: world.id(bot),
        createdAt: new Date(NOW - place * 1000),
      });
    // A bot can have left the group since.
    await chat(world, name, `${name}-chat`, [...bots, "snapshots-other"], roll);
  }
  await chosen(world);
}

const CHOSEN = ["private", "asks", "sealed", "retry", "answered", "peer", "takeover"];

/** What the drawn chats seldom or never have. */
async function chosen(world) {
  const roll = dice(20_000);
  const machine = (name, bot, extra) => computer(world, name, bot, roll, extra);
  const named = (name) => `snapshots-${name}`;
  for (const name of CHOSEN) {
    const owner = name === "private" ? { conversationMode: "private" } : {};
    await world.bot(named(name), "ann", "home", owner);
    if (name !== "private") await world.thread(named(`${name}-chat`), named(name));
  }
  for (const person of ["ann", "bob"]) {
    const thread = named(`private-${person}`);
    await world.insert("threads", {
      id: world.id(thread),
      spaceId: world.id("home"),
      memberBotId: world.id(named("private")),
      memberUserId: world.id(person),
      userId: world.id(person),
    });
    await world.run(named(`private-run-${person}`), named("private"), thread, person, {
      status: "waiting_takeover",
    });
  }
  await machine(named("private-computer"), named("private"), {
    scope: "member",
    scopeKey: `member:${world.id(named("private"))}:${world.id("ann")}`,
    userId: world.id("ann"),
    memberBotId: world.id(named("private")),
    kind: "docker",
    state: "running",
  });
  const say = (chat, seq, blocks, extra = {}) =>
    world.insert("messages", {
      id: world.id(named(`${chat}-${seq}`)),
      threadId: world.id(named(`${chat}-chat`)),
      seq,
      role: "bot",
      blocks: JSON.stringify(blocks),
      createdAt: new Date(NOW - DAY + seq * 1000),
      ...extra,
    });
  const by = (person) => ({ role: "user", authorUserId: world.id(person) });
  // Helpers work in a chat of their own and ask in the one that started them.
  await world.insert("threads", {
    id: world.id(named("helper-chat")),
    spaceId: world.id("home"),
    helperBotId: world.id(named("asks")),
    userId: world.id("ann"),
  });
  await say("asks", 0, [text("Go")], by("ann"));
  await say("answered", 0, [text("Go")], by("ann"));
  for (const [name, status, source] of [
    ["running", "running", "asks-0"],
    ["elsewhere", "running", "answered-0"],
    ["ended", "completed", "asks-0"],
    ["waiting", "waiting_input", "asks-0"],
    ["takeover", "waiting_takeover", "asks-0"],
  ]) {
    await world.run(named(`helper-${name}`), named("asks"), named("helper-chat"), "ann", {
      status,
      trigger: "helper",
      sourceMessageId: world.id(named(source)),
    });
    await say("asks", 1 + (await count(world, named("asks-chat"))), [question("pending")], {
      botId: world.id(named("asks")),
      runId: world.id(named(`helper-${name}`)),
    });
  }
  await say("asks", 20, [question("accepted")], { runId: world.id(named("helper-running")) });
  // A failed reply, and what was said since.
  for (const [name, more] of [
    ["retry", []],
    ["answered", [[[text("Again")], by("bob")]]],
    [
      "peer",
      [
        [
          [{ kind: "bot_message_received", fromBotId: "p", fromBotName: "P", text: "Saved" }],
          { role: "user" },
        ],
      ],
    ],
  ]) {
    await say(name, 1, [text("Do it"), file("notes.txt")], by("ann"));
    await world.run(named(`${name}-run`), named(name), named(`${name}-chat`), "ann", {
      status: "failed",
      error: "It broke",
      sourceMessageId: world.id(named(`${name}-1`)),
    });
    for (const [index, [blocks, extra]] of more.entries())
      await say(name, 2 + index, blocks, extra);
    await failed(world, name, { retryable: true });
  }
  await say("takeover", 1, [ask("Take over?")], by("ann"));
  await failed(world, "takeover", { retryable: "yes" });
  await say("sealed", 1, [text("A secret plan")], by("ann"));
  await world.run(named("sealed-run"), named("sealed"), named("sealed-chat"), "ann", {
    status: "running",
    sourceMessageId: world.id(named("sealed-1")),
  });
  for (const [seq, [type, payload]] of [
    ["thread.progress", { delta: "Writing the plan" }],
    ["agent.tool.called", { name: "web_search" }],
    ["thread.progress", { delta: "." }],
    ["thread.subagent", { agentId: "one", name: "Scout", task: "Look", status: "running" }],
  ].entries())
    await world.insert("events", {
      id: world.id(named(`sealed-event-${seq}`)),
      spaceId: world.id("home"),
      threadId: world.id(named("sealed-chat")),
      botId: world.id(named("sealed")),
      runId: world.id(named("sealed-run")),
      seq,
      type,
      payload: JSON.stringify(payload),
    });
  await world.seal([
    ["message", named("sealed-1"), ["blocks"]],
    ...[0, 1, 2, 3].map((seq) => ["event", named(`sealed-event-${seq}`), ["payload"]]),
  ]);
}

async function count(world, thread) {
  const sql = `SELECT count(*)::int AS count FROM "messages" WHERE "threadId" = $1`;
  return (await world.owner.query(sql, [world.id(thread)])).rows[0].count;
}

const failed = (world, name, payload) =>
  world.insert("events", {
    id: world.id(`snapshots-${name}-failure`),
    spaceId: world.id("home"),
    threadId: world.id(`snapshots-${name}-chat`),
    botId: world.id(`snapshots-${name}`),
    runId: world.id(`snapshots-${name}-run`),
    seq: 0,
    type: "run.failed",
    payload: JSON.stringify(payload),
  });

const get = (input, as = "ann") => ({
  call: "threads/get",
  as,
  input: (world) =>
    Object.fromEntries(Object.entries(input).map(([key, name]) => [key, world.id(name)])),
  unorderedLog: true,
});

export const steps = [
  ...Array.from({ length: DRAWN }, (_, index) => get({ botId: `snapshots-${index}` })),
  ...Array.from({ length: GROUPS }, (_, index) => get({ groupId: `snapshots-group-${index}` })),
  ...Array.from({ length: 30 }, (_, index) => get({ botId: `snapshots-${index}` }, "bob")),
  ...CHOSEN.flatMap((name) => [
    get({ botId: `snapshots-${name}` }),
    get({ botId: `snapshots-${name}` }, "bob"),
  ]),
  get({ botId: "missing" }),
  get({ groupId: "missing" }),
  get({ botId: "snapshots-0" }, "cat"),
];

export const tables = [];
