import { randomUUID } from "node:crypto";
import { ALLOW, ask, EVERY, file, product, received, recorded, sent, text } from "../../blocks.mjs";
import { ago, DAY, NOW } from "../../world.mjs";

/** A reply to an earlier message of the same chat, by that one's place. */
const replyTo = (seq, extra = {}) => ({ replies: seq, ...extra });
const quotes = (...all) =>
  all.map(([quote, comment]) => ({ quote, ...(comment ? { comment } : {}) }));

/** Chats by name: the messages in them, oldest first, as [blocks, more]. */
const CHATS = {
  main: [
    [[text("Hello **there**")], { role: "user", by: "ann" }],
    [[text("Hi!"), { kind: "steps", steps: [{ label: "Looked", count: 2 }] }]],
    [[text("👍")], { role: "user", by: "ann", ...replyTo(1) }],
    [[text("About that")], { role: "user", by: "bob", ...replyTo(1, { replyQuote: "Hi!" }) }],
    [
      [text("On two things")],
      {
        role: "user",
        by: "gone",
        ...replyTo(0, {
          replyQuote: "Hello",
          replyQuotes: quotes(["Hello", "this"], ["there"]),
        }),
      },
    ],
    [[text("Of nobody")], { role: "user", by: "nobody", clientNonce: "call:c-1:2" }],
    [[file("picture.png", "image"), file("notes.txt")]],
    [[text("Look")], replyTo(6)],
    [
      [
        {
          kind: "products",
          items: [
            product("Shoes", { href: "https://shop.example/shoes", price: "$5" }),
            product("Room", { href: "https://hotel.example/room", isHotel: true }),
            product("Hat"),
            product("Bag", { href: "http://shop.example/bag" }),
            product("Script", { href: "javascript:alert(1)" }),
          ],
        },
      ],
    ],
    [
      [
        {
          kind: "app_connect",
          provider: "p",
          name: "Mail",
          description: "d",
          logo: null,
          status: "pending",
          by: "bob",
        },
      ],
    ],
    [
      [
        {
          kind: "app_connect",
          provider: "p",
          name: "Chat",
          description: "d",
          logo: null,
          status: "pending",
          by: "ann",
        },
      ],
    ],
    [[text("To the card")], replyTo(9)],
    [[received("Please", { intent: "request" })], { run: "peer" }],
    [[{ kind: "steps", steps: [] }], { run: "peer" }],
    [[text("For the other bot")], { run: "peer" }],
    [[text("Working quietly")], { run: "background" }],
    [[ask("May I?")], { run: "background" }],
    [[{ kind: "steps", steps: [] }], { run: "ordinary" }],
    [[text("Beside odd ones"), 5, { no: "kind" }]],
    [{ kind: "text" }, {}],
    [[recorded("words &lt;said&gt;")], { role: "user", by: "ann" }],
    [[text("Odd quotes")], { role: "user", by: "ann", replyQuotes: [{ no: 1 }] }],
    [[text("Between")], { role: "system" }],
    [[text("On odd ones")], replyTo(18)],
    [[text("On what is no list")], replyTo(19)],
    [[text("The last one")], { run: "ordinary", replyQuote: "" }],
  ],
  every: EVERY.map((blocks) => [blocks]),
  strange: [
    [[text("Broken", { peerInline: "yes" })]],
    [[{ kind: "from-the-future", text: "Unknown" }, text("beside it")]],
    [[recorded("of an older release"), { kind: "ask" }]],
    [[file("x"), { kind: "image" }, { kind: "voice_call", durationSeconds: 5 }]],
  ],
  empty: [],
  odd: [[[text("Of a role nobody has")], { role: "tool" }]],
  steps: [
    [[text("Seen")]],
    ...Array.from({ length: 40 }, () => [[{ kind: "steps", steps: [] }], { run: "steps-peer" }]),
  ],
  long: Array.from({ length: 330 }, (_, index) => [
    [index % 7 ? text(`Message ${index}`) : received(`Receipt ${index}`)],
  ]),
  receipts: [
    [[text("Far up")]],
    [[received("A saved update", { markUnread: true })]],
    ...Array.from({ length: 120 }, (_, index) => [
      [received(`Receipt ${index}`, index === 60 ? { hasSharedFiles: true } : {})],
    ]),
    [[text("Newest reply")]],
    ...Array.from({ length: 150 }, (_, index) => [[sent(`Told ${index}`)]]),
  ],
  waiting: [
    [[text("Buy these")], { role: "user", by: "ann" }],
    [[ask("Which size?")], { run: "waiting" }],
    [[sent("I wait", { intent: "status" })], { run: "waiting" }],
    [[recorded("said")], { role: "user", by: "ann" }],
  ],
  allowing: [[[ask("Allow?", { approvalEffectId: "e", actions: ALLOW })], { run: "allowing" }]],
  passed: [
    [[ask("Which size?")], { run: "passed" }],
    [[text("Something else")], { role: "user", by: "ann" }],
  ],
  own: [[[text("Between us")], { role: "user", by: "ann" }], [[text("Yes")]]],
  old: [[[text("From before")], { role: "user", by: "ann" }]],
  group: [
    [[text("All of you")], { role: "user", by: "bob" }],
    [[text("Here"), { kind: "steps", steps: [] }], { bot: "threads-main" }],
    [[text("Here too")], { bot: "threads-second" }],
    [[text("I was here")], { bot: "threads-elsewhere" }],
  ],
  sealed: [
    [[text("Sealed **hello**")], { role: "user", by: "ann" }],
    [
      [
        text("Sealed answer"),
        { kind: "products", items: [product("Cup", { href: "https://shop.example/cup" })] },
      ],
      replyTo(0, { replyQuote: "hello", replyQuotes: quotes(["hello", "sealed"], ["Sealed"]) }),
    ],
    [[ask("Sealed question?")], { run: "sealed" }],
  ],
};

async function chat(world, name, bot, thread = `chat-${name}`, start = 0) {
  const messages = CHATS[name];
  for (const [index, [blocks, more = {}]] of messages.entries()) {
    const { by, bot: from, run, replies, role = "bot", replyQuotes, ...extra } = more;
    const known = Array.isArray(blocks)
      ? blocks.map((block) => {
          const { by: whose, ...rest } = block ?? {};
          return whose ? { ...rest, requestedByUserId: world.id(whose) } : block;
        })
      : blocks;
    const seq = start + index;
    await world.insert("messages", {
      id: world.id(`${name}-${seq}`),
      threadId: world.id(thread),
      seq,
      role,
      blocks: JSON.stringify(known),
      createdAt: new Date(NOW - DAY + seq * 1000),
      ...(role === "bot" ? { botId: world.id(from ?? bot) } : {}),
      ...(by ? { authorUserId: world.id(by) } : {}),
      ...(run ? { runId: world.id(`run-${run}`) } : {}),
      ...(replies === undefined
        ? {}
        : { replyToMessageId: world.id(`${name}-${start + replies}`) }),
      ...(replyQuotes ? { replyQuotes: JSON.stringify(replyQuotes) } : {}),
      ...extra,
    });
  }
  await world.owner.query(`UPDATE "threads" SET "nextMessageSeq" = $2 WHERE "id" = $1`, [
    world.id(thread),
    start + messages.length,
  ]);
}

const read = (world, thread, person, extra = {}) =>
  world.insert("thread_reads", {
    threadId: world.id(thread),
    userId: world.id(person),
    spaceId: world.id("home"),
    ...extra,
  });

export async function seed(world) {
  const bot = (name, person, extra) => world.bot(`threads-${name}`, person, "home", extra);
  const shared = [
    "main",
    "every",
    "empty",
    "odd",
    "steps",
    "long",
    "receipts",
    "waiting",
    "allowing",
  ];
  for (const name of [...shared, "passed", "sealed"]) {
    await bot(name, "ann", { name: name === "every" ? "Ａda  — Løve_Ⅷ!" : `Bot ${name}` });
    await world.thread(`chat-${name}`, `threads-${name}`);
  }
  await bot("own", "ann", { conversationMode: "private" });
  await bot("old", "ann", { archivedAt: ago(1), name: "!?" });
  await world.thread("chat-old", "threads-old");
  await bot("second", "ann", { notifyOnFinish: false });
  await world.thread("chat-second", "threads-second");
  await world.bot("threads-elsewhere", "cat", "away");
  for (const person of ["ann", "bob"])
    await world.insert("threads", {
      id: world.id(`chat-own-${person}`),
      spaceId: world.id("home"),
      memberBotId: world.id("threads-own"),
      memberUserId: world.id(person),
      userId: world.id(person),
    });
  for (const [name, bots, extra] of [
    ["group", ["main", "second"], {}],
    ["group-closed", ["main", "old"], {}],
    ["group-old", ["main", "second"], { archivedAt: ago(1) }],
  ]) {
    await world.insert("chat_groups", {
      id: world.id(name),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      name: `The ${name}`,
      updatedAt: ago(1),
      ...extra,
    });
    await world.insert("threads", {
      id: world.id(`chat-${name}`),
      spaceId: world.id("home"),
      groupId: world.id(name),
      userId: world.id("ann"),
    });
    for (const [index, member] of bots.entries())
      await world.insert("chat_group_members", {
        id: world.id(`${name}-${member}`),
        groupId: world.id(name),
        botId: world.id(`threads-${member}`),
        createdAt: new Date(NOW - DAY + index),
      });
  }
  const run = (name, of, extra) =>
    world.run(`run-${name}`, `threads-${of}`, `chat-${of}`, "ann", extra);
  await run("peer", "main", { trigger: "bot_message" });
  await run("background", "main", { trigger: "tickets" });
  await run("steps-peer", "steps", { trigger: "bot_message" });
  for (const name of ["waiting", "allowing", "passed", "sealed"])
    await run(name, name, { status: "waiting_input" });
  await run("ordinary", "main");
  for (const name of shared) await chat(world, name, `threads-${name}`);
  await chat(world, "passed", "threads-passed");
  // Chats at the ends of what an export takes.
  for (const [name, count, words] of [
    ["many", 20_001, "repeat('x', 1)"],
    ["most", 20_000, "repeat('x', 1)"],
    ["large", 20, `repeat('"', 600000)`],
    ["bulky", 12, "repeat('x', 600000)"],
  ]) {
    await bot(name, "ann");
    await world.thread(`chat-${name}`, `threads-${name}`);
    await world.owner.query(
      `INSERT INTO "messages" ("id", "threadId", "seq", "role", "blocks", "createdAt")
        SELECT $1 || place, $2, place, 'bot', jsonb_build_array(jsonb_build_object('kind', 'text', 'text', ${words})), $3
        FROM generate_series(1, $4::int) AS place`,
      [world.id(`${name}-`), world.id(`chat-${name}`), ago(1), count],
    );
  }
  await chat(world, "sealed", "threads-sealed");
  await chat(world, "own", "threads-own", "chat-own-ann");
  await chat(world, "old", "threads-old");
  await chat(world, "group", "threads-main");

  // What the runs left behind.
  const at = (seconds) => new Date(NOW - DAY + seconds * 1000);
  const update = (table, name, row) =>
    world.owner.query(
      `UPDATE "${table}" SET ${Object.keys(row).map((key, index) => `"${key}" = $${index + 2}`)} WHERE "id" = $1`,
      [world.id(name), ...Object.values(row)],
    );
  await update("runs", "run-ordinary", {
    sourceMessageId: world.id("main-0"),
    status: "failed",
    error: '429 {"error":{"message":"Rate limit reached","type":"rate_limit_error"}}',
    modelProvider: "openai",
    createdAt: at(2),
    startedAt: at(3.25),
    firstResponseAt: at(9),
    completedAt: at(140),
  });
  await run("asked", "main", {
    sourceMessageId: world.id("main-3"),
    status: "from-the-future",
    trigger: "follow_up",
    modelProvider: "somebody-else",
    error: "It broke",
    createdAt: at(4),
  });
  await run("continued", "main", {
    sourceMessageId: world.id("main-4"),
    trigger: "messaging",
    createdAt: at(4.5),
    startedAt: at(4.6),
    firstResponseAt: at(8),
    completedAt: at(6),
  });
  await run("scheduled", "main", {
    sourceMessageId: world.id("main-5"),
    trigger: "schedule",
    createdAt: at(100),
  });
  await world.run("run-of-bob", "threads-main", "chat-main", "bob", {
    sourceMessageId: world.id("main-3"),
    createdAt: at(5),
  });
  for (const [index, person] of ["ann", "ann", "bob"].entries())
    await world.insert("steering_messages", {
      id: world.id(`steering-${index}`),
      messageId: world.id("main-20"),
      botId: world.id(["threads-main", "threads-second", "threads-every"][index]),
      userId: world.id(person),
      runId: index === 1 ? null : world.id("run-ordinary"),
    });
  for (const fence of [1, 2])
    await world.insert("attempts", {
      id: world.id(`attempt-${fence}`),
      runId: world.id("run-ordinary"),
      fence,
      status: "failed",
    });
  for (const [index, extra] of [{}, { createdAt: at(1) }, { totalTokens: null }].entries())
    await world.insert("usage_records", {
      id: world.id(`usage-${index}`),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      runId: world.id("run-ordinary"),
      provider: "openai",
      model: "m",
      totalTokens: 1200 + index,
      createdAt: at(50),
      ...extra,
    });
  let events = 0;
  const event = (name, of, type, payload, runId) =>
    world.insert("events", {
      id: world.id(`event-${name}`),
      spaceId: world.id("home"),
      threadId: world.id(`chat-${of}`),
      botId: world.id(`threads-${of}`),
      seq: events++,
      type,
      payload: JSON.stringify(payload),
      ...(runId ? { runId: world.id(`run-${runId}`) } : {}),
    });
  const tool = (name, durationMs, outcome = "succeeded") => ({ name, durationMs, outcome });
  const TOOLS = [
    tool("web_search", 65_432),
    tool("a_private_tool", 9_949, "error"),
    tool("a_private_tool", 9_950, "paused"),
    tool("web_search", 0),
    tool("web_search", 1.5),
    tool("web_search", 5, "odd"),
    { name: "web_search" },
    null,
  ];
  for (const [index, payload] of TOOLS.entries())
    await event(`tool-${index}`, "main", "agent.tool.completed", payload, "ordinary");
  await event("other", "main", "run.completed", {}, "ordinary");
  await event("first", "every", "run.completed", {});

  // Scripts a run wrote.
  const script = (runId, extra = {}) => ({
    runId: world.id(runId),
    source: "return 1",
    replay: false,
    durationMs: 3,
    inputBytes: 1,
    outputBytes: 2,
    outcome: "ok",
    calls: [{ name: "web_search", status: "ok", more: 1 }],
    ...extra,
  });
  const scripts = (task, value) =>
    update("tasks", task, { codeModeActivity: value && JSON.stringify(value) });
  await scripts("task-run-ordinary", [
    script("run-ordinary"),
    script("run-peer"),
    script("run-ordinary", { source: null, extra: 1 }),
  ]);
  await scripts("task-run-peer", [script("run-peer", { calls: 5 })]);
  await scripts("task-run-background", [script("run-background")]);
  await update("tasks", "task-run-background", { createdAt: ago(8) });
  await scripts("task-run-sealed", [script("run-sealed")]);

  // Pins and carts.
  await update("messages", "main-0", { pinnedAt: at(10) });
  await update("messages", "main-6", { pinnedAt: at(20) });
  await update("messages", "main-13", { pinnedAt: at(30) });
  await update("messages", "main-18", { pinnedAt: at(40) });
  for (let index = 1; index < 23; index += 1)
    await update("messages", `long-${index}`, { pinnedAt: at(index) });
  await update("messages", "every-46", { pinnedAt: at(1) });
  world.saved.entries = Object.fromEntries(
    ["shoes", "bag", "room", "old", "gone", "cup"].map((name) => [name, randomUUID()]),
  );
  const { entries } = world.saved;
  const entry = (name, index, days = 1) => ({
    entryId: entries[name],
    index,
    addedAt: ago(days).getTime(),
  });
  await update("messages", "main-8", {
    cartEntries: JSON.stringify([
      entry("old", 0, 20),
      entry("bag", 3, 3),
      entry("room", 1, 2),
      entry("gone", 9, 1.5),
      entry("shoes", 0),
    ]),
    cartedAt: ago(1),
  });
  await update("messages", "main-14", {
    cartEntries: JSON.stringify([entry("cup", 0)]),
    cartedAt: ago(1),
  });
  await update("messages", "every-22", { cartEntries: JSON.stringify([5]), cartedAt: ago(1) });

  // Chats beside a message.
  const side = (name, message, person, extra = {}) =>
    world.insert("threads", {
      id: world.id(`side-${name}`),
      spaceId: world.id("home"),
      memberUserId: world.id(person),
      userId: world.id(person),
      sideChatOfMessageId: world.id(message),
      ...extra,
    });
  await side("one", "main-1", "ann", { createdAt: ago(0.5) });
  await side("two", "main-3", "ann", { createdAt: ago(0.7) });
  await side("bare", "main-1", "ann");
  await side("bob", "main-1", "bob");
  await side("sealed", "sealed-1", "ann");
  CHATS["side-one"] = [
    [[text("Not the person")]],
    [[file("x"), text("What is\nthis?"), text("more")], { role: "user", by: "ann" }],
    [[text("Later")], { role: "user", by: "ann" }],
  ];
  CHATS["side-two"] = [[[file("x")], { role: "user", by: "ann" }]];
  CHATS["side-bob"] = [[[text("Mine")], { role: "user", by: "bob" }]];
  CHATS["side-sealed"] = [[[text("Sealed question")], { role: "user", by: "ann" }]];
  for (const name of ["one", "two", "bob", "sealed"])
    await chat(world, `side-${name}`, "threads-main", `side-${name}`);

  // How far people read.
  await read(world, "chat-main", "ann", { unread: true, lastReadSeq: 5 });
  await read(world, "chat-main", "bob", { unread: true, lastReadSeq: 25 });
  await read(world, "chat-steps", "ann", { unread: true, lastReadSeq: 0 });
  await read(world, "chat-long", "ann", { unread: true, lastReadSeq: 10, snoozedUntil: ago(1) });
  await read(world, "chat-waiting", "ann", { lastReadSeq: 1, snoozedUntil: ago(-1) });
  await read(world, "chat-second", "ann", { muted: true });

  world.seal([
    ...CHATS.sealed.map((_, index) => ["message", `sealed-${index}`, ["blocks", "replyQuotes"]]),
    ["message", "side-sealed-0", ["blocks"]],
    ["task", "task-run-sealed", ["codeModeActivity", "prompt"]],
  ]);
}

const of = (name, more) => (world) => ({
  botId: world.id(`threads-${name}`),
  ...(typeof more === "function" ? more(world) : more),
});
const inGroup = (name, more) => (world) => ({
  groupId: world.id(name),
  ...(typeof more === "function" ? more(world) : more),
});
const inSide = (name, side, more) =>
  of(name, (world) => ({ sideThreadId: world.id(`side-${side}`), ...more }));
const step = (call, input, extra = {}) => ({
  call: `threads/${call}`,
  as: "ann",
  input,
  unorderedLog: true,
  ...extra,
});
const each = (call, inputs, extra) => inputs.map((input) => step(call, input, extra));
const message = (name) => (world) => ({ messageId: world.id(name) });
const shown = (thread, more) => (world) => ({
  expectedThreadId: world.id(`chat-${thread}`),
  ...(typeof more === "function" ? more(world) : more),
});

const TARGETS = [
  of("main"),
  of("own"),
  of("old"),
  of("elsewhere"),
  of("missing"),
  inGroup("group"),
  inGroup("group-closed"),
  inGroup("group-old"),
  inSide("main", "one"),
  inSide("main", "bob"),
  inSide("every", "one"),
  {},
];

const names = [...Object.keys(CHATS)].filter((name) => !["own", "group"].includes(name));

const LATER = new Date(NOW + 3 * DAY).toISOString();

export const steps = [
  ...each("head", TARGETS),
  step("head", of("main"), { as: "bob" }),
  step("head", of("own"), { as: "bob" }),
  step("head", of("main"), { as: undefined }),
  ...each("messages", TARGETS),
  ...each(
    "messages",
    names.map((name) => of(name)),
  ),
  ...each(
    "messages",
    names.map((name) => of(name, { includePeerRuns: true })),
  ),
  ...each(
    "messages",
    names.map((name) => of(name, { includePeerReceipts: true })),
  ),
  ...each("messages", [
    of("main", { before: 0 }),
    of("main", { before: 7 }),
    of("main", { before: 2_147_483_647 }),
    of("long", { before: 230 }),
    of("long", { before: 100 }),
    of("receipts", { before: 122 }),
    of("receipts", { before: 123 }),
    of("receipts", { before: 200, includePeerReceipts: true }),
    of("main", { around: {} }),
    of("main", { around: { seq: 3 } }),
    of("main", { around: { seq: 9_000_000 }, before: 4 }),
    of("main", { around: { seq: 14 }, includePeerRuns: true }),
    of("long", { around: { seq: 200 } }),
    of("long", { around: { seq: 20 } }),
    of("long", (world) => ({ around: { messageId: world.id("long-300") } })),
    of("long", (world) => ({ around: { messageId: world.id("long-300"), seq: 10 } })),
    of("long", (world) => ({ around: { messageId: world.id("main-3") }, before: 5 })),
    of("empty", { around: { seq: 0 } }),
    of("main", { around: { seq: -1 } }),
    of("main", { before: 1.5 }),
  ]),
  step("messages", of("main"), { as: "bob" }),
  step("messages", of("own"), { as: "bob" }),
  step("messages", of("main"), { as: "cat" }),
  ...["group", "group-closed", "group-old", "missing"].map((name) => ({
    call: "groups/get",
    as: "ann",
    input: inGroup(name),
  })),
  { call: "groups/get", as: "bob", input: inGroup("group") },

  ...each("exportMarkdown", TARGETS),
  ...each(
    "exportMarkdown",
    names.map((name) => of(name)),
  ),
  step("exportMarkdown", of("main"), { as: "bob" }),
  ...each(
    "exportMarkdown",
    ["many", "most", "large", "bulky"].map((name) => of(name)),
  ),

  ...each("diagnose", TARGETS),
  ...["main-0", "main-3", "main-4", "main-5", "main-20", "main-25", "every-0", "missing"].map(
    (name) => step("diagnose", of("main", message(name))),
  ),
  step("diagnose", of("main", message("main-3")), { as: "bob" }),
  step("diagnose", of("main", shown("main"))),
  step("diagnose", of("main", shown("every"))),

  ...each("codeModeActivity", [
    (world) => ({ threadId: world.id("chat-main"), messageId: world.id("main-25") }),
    (world) => ({ threadId: world.id("chat-main"), messageId: world.id("main-12") }),
    (world) => ({ threadId: world.id("chat-main"), messageId: world.id("main-15") }),
    (world) => ({ threadId: world.id("chat-main"), messageId: world.id("main-0") }),
    (world) => ({ threadId: world.id("chat-every"), messageId: world.id("main-25") }),
    (world) => ({ threadId: world.id("chat-sealed"), messageId: world.id("sealed-2") }),
    (world) => ({ threadId: world.id("chat-waiting"), messageId: world.id("waiting-1") }),
  ]),
  step(
    "codeModeActivity",
    (world) => ({ threadId: world.id("chat-main"), messageId: world.id("main-25") }),
    { as: "bob" },
  ),

  ...each("pins", [...TARGETS, of("long"), of("every"), of("sealed")]),
  ...[
    ["main", "main-25", true],
    ["main", "main-25", true],
    ["main", "main-0", false],
    ["main", "main-0", false],
    ["main", "main-2", true],
    ["main", "main-12", true],
    ["main", "main-13", true],
    ["main", "main-15", true],
    ["main", "main-18", true],
    ["main", "main-22", true],
    ["main", "every-0", true],
    ["main", "missing", true],
    ["main", "missing", false],
    ["sealed", "sealed-1", true],
    ["long", "long-100", true],
    ["old", "old-0", true],
    ["every", "every-0", true],
    ["every", "every-1", true],
    ["every", "every-2", true],
    ["every", "every-3", true],
    ["every", "every-5", true],
    ["every", "every-43", true],
    ["every", "every-47", true],
  ].map(([name, id, pinned]) =>
    step(
      "setPin",
      of(name, (world) => ({ messageId: world.id(id), pinned })),
    ),
  ),
  step(
    "setPin",
    inGroup("group", (world) => ({ messageId: world.id("group-0"), pinned: true })),
    {
      as: "bob",
    },
  ),
  ...each("pins", [of("main"), of("long"), of("every"), of("sealed"), inGroup("group")]),

  ...[
    "main",
    "every",
    "strange",
    "waiting",
    "allowing",
    "passed",
    "sealed",
    "old",
    "second",
  ].flatMap((name) =>
    [undefined, {}].map((checkout) => step("cart", of(name, shown(name, { checkout })))),
  ),
  step("cart", of("main", shown("every"))),
  step("cart", of("main")),
  step("cart", inGroup("group", shown("group"))),
  step("cart", inGroup("group", shown("group", { checkout: {} }))),
  ...["main", "old", "waiting"].map((name) =>
    step(
      "cart",
      inGroup(
        "group",
        shown("group", (world) => ({ checkout: { botId: world.id(`threads-${name}`) } })),
      ),
    ),
  ),
  step("cart", of("waiting", shown("waiting", { checkout: {} })), { as: "bob" }),
  ...[
    ["main", "main-8", 0],
    ["main", "main-8", 1],
    ["main", "main-8", 2],
    ["main", "main-8", 3],
    ["main", "main-8", 4],
    ["main", "main-8", 5],
    ["main", "main-8", 9_000_000_000],
    ["main", "main-0", 0],
    ["main", "main-13", 0],
    ["main", "missing", 0],
    ["every", "every-22", 0],
    ["sealed", "sealed-1", 0],
    ["old", "old-0", 0],
  ].map(([name, id, index]) =>
    step(
      "addCartItem",
      of(
        name,
        shown(name, (world) => ({ messageId: world.id(id), index })),
      ),
    ),
  ),
  step("cart", of("sealed", shown("sealed"))),
  ...[["shoes"], ["shoes", "room"], ["old"], ["missing"]].map((entries) =>
    step(
      "clearCart",
      of(
        "main",
        shown("main", (world) => ({
          only: entries.map((name) => world.saved.entries[name] ?? name),
        })),
      ),
    ),
  ),
  step("clearCart", of("every", shown("every", { only: ["x"] }))),
  step("clearCart", of("main", shown("every", { only: ["x"] }))),
  step("clearCart", of("main", shown("main", { only: [] }))),
  step("cart", of("main", shown("main"))),

  ...each("sideChats", [
    of("main"),
    of("sealed"),
    of("every"),
    of("own"),
    of("old"),
    of("missing"),
  ]),
  step("sideChats", of("main"), { as: "bob" }),
  ...[
    ["main", "main-1", undefined],
    ["main", "main-1", "again"],
    ["main", "main-1", "again"],
    ["main", "main-9", "again"],
    ["main", "main-10", "\u2028 ü\ud83d\ude00"],
    ["main", "main-9", undefined],
    ["main", "every-1", undefined],
    ["main", "missing", undefined],
    ["own", "own-1", "again"],
    ["old", "old-0", "again"],
    ["sealed", "sealed-0", "again"],
  ].map(([name, id, clientNonce]) =>
    step(
      "startSideChat",
      of(name, (world) => ({ messageId: world.id(id), clientNonce })),
    ),
  ),
  step(
    "startSideChat",
    of("main", (world) => ({ messageId: world.id("main-1"), clientNonce: "again" })),
    {
      as: "bob",
    },
  ),

  step("markRead", of("main", { displayedSeq: 3 })),
  step("markRead", of("main", { displayedSeq: 8 })),
  step("markRead", of("main", { displayedSeq: 25 })),
  step("markRead", of("main")),
  step("markRead", of("main"), { as: "bob" }),
  step("markRead", of("steps", { displayedSeq: 1 })),
  step("markRead", of("long", { displayedSeq: 9_000_000_000 })),
  step("markRead", of("long")),
  step("markRead", of("waiting")),
  step("markRead", of("empty")),
  step("markRead", of("own")),
  step("markRead", of("old")),
  step("markRead", inGroup("group"), { as: "bob" }),
  step("markUnread", of("main")),
  step("markUnread", of("empty")),
  step("markUnread", of("own")),
  step("markUnread", inGroup("group")),
  step("markUnread", of("main", message("main-7"))),
  step("markUnread", of("long", message("long-0"))),
  step("markUnread", of("long", message("main-7"))),
  step("markUnread", of("second", message("missing"))),
  step("markUnread", inGroup("group", message("group-1")), { as: "bob" }),
  step("markRead", of("main", { displayedSeq: 4 })),
  step("markRead", of("main", { displayedSeq: 40 })),
  ...[LATER, "2020-01-01T00:00:00Z", "2999-01-01T00:00:00Z", "soon", null].flatMap((until) =>
    ["main", "every"].map((name) => step("snooze", of(name, { until }))),
  ),
  step("snooze", of("main", { until: LATER.replace("Z", "+02:00") })),
  step("snooze", inGroup("group", { until: LATER })),
  step("snooze", of("old", { until: LATER })),
  step("snooze", of("empty", { until: null }), { as: "bob" }),
  ...[true, true, false, false].flatMap((muted) =>
    ["main", "second", "own", "old"].map((name) => step("mute", of(name, { muted }))),
  ),
  step("mute", of("own", { muted: true }), { as: "bob" }),
  step("mute", of("second", { muted: false }), { as: "bob" }),
  step("mute", inGroup("group", { muted: false })),
  step("mute", inGroup("group", { muted: true })),
  step("mute", inGroup("group-old", { muted: true })),
];

export const tables = ["threads", "thread_reads", "events"];
export const queries = {
  messages: `SELECT jsonb_build_object('id', message."id", 'pinned', message."pinnedAt", 'cart', jsonb_path_query_array(message."cartEntries", '$[*].index'), 'carted', message."cartedAt") AS row
    FROM "messages" AS message JOIN "threads" AS thread ON thread."id" = message."threadId"
    WHERE thread."spaceId" LIKE $1 AND (message."pinnedAt" IS NOT NULL OR message."cartEntries" <> '[]')`,
};
