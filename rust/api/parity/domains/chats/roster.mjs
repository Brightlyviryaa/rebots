import { ago, NOW } from "../../world.mjs";

const text = (words, extra = {}) => ({ kind: "text", text: words, ...extra });
const received = (extra = {}) => ({
  kind: "bot_message_received",
  peerBotId: "p",
  peerBotName: "P",
  text: "t",
  ...extra,
});

/** Chats by the name of their bot: the messages in them, oldest first, as [blocks, more]. */
const CHATS = {
  plain: [[[text("Older")]], [[text("**Newest** `message`")]]],
  empty: [],
  image: [[[text("Under the image")]], [[{ kind: "image", url: "u" }]]],
  odd: [[[text("Beside odd ones"), 5, { no: "kind" }, [1]]]],
  broken: [[[text("Under what is no list")]], [{ kind: "text" }]],
  delivery: [[[text("Seen")]], [[{ kind: "delivery" }, text("A prompt")]]],
  background: [
    [[text("Before")]],
    [[text("Working quietly")], { runId: "roster-run-background" }],
    [[{ kind: "ask" }, text("May I?")], { runId: "roster-run-background" }],
  ],
  silent: [[[text("Before")]], [[text("Quiet")], { runId: "roster-run-background" }]],
  peer: [
    [[text("Before")]],
    [[received({ intent: "request" })], { runId: "roster-run-peer" }],
    [[text("For the other bot")], { runId: "roster-run-peer" }],
  ],
  inline: [
    [[text("Before")]],
    [[text("Said to both", { peerInline: true })], { runId: "roster-run-peer" }],
  ],
  asks: [[[text("B")]], [[{ kind: "ask" }, text("Asks")], { runId: "roster-run-peer" }]],
  relay: [
    [[received({ intent: "result" })], { runId: "roster-run-peer" }],
    [[text("It is done")], { runId: "roster-run-peer" }],
  ],
  threaded: [
    [[text("The question")]],
    [[received()], { runId: "roster-run-peer", replies: 0 }],
    [[{ kind: "steps" }], { runId: "roster-run-peer" }],
    [[{ kind: "page", text: "A page" }], { runId: "roster-run-peer" }],
  ],
  receipts: [
    [[text("Before")]],
    [[{ kind: "bot_message_sent" }, text("Sent")]],
    [[received({ intent: null })], {}],
  ],
  long: [
    [[text("Far up")]],
    ...Array.from({ length: 40 }, () => [[{ kind: "steps" }], { runId: "roster-run-peer" }]),
  ],
  textless: [
    [[text("Behind many")]],
    ...Array.from({ length: 35 }, (_, index) => [[index % 2 ? { kind: "steps" } : text("  ")]]),
  ],
  endless: [[[text("Too far up")]], ...Array.from({ length: 80 }, () => [[{ kind: "steps" }]])],
};
const RUNS = {
  queued: ["queued", "running"],
  waiting: ["waiting_input", "running", "queued"],
  leased: ["queued", "leased"],
  failed: ["failed"],
  recovering: ["failed", "running"],
  blocked: ["failed", "waiting_takeover"],
  finished: ["completed", "failed"],
};

export async function seed(world) {
  const id = (name) => world.id(`roster-${name}`);
  const message = (thread, seq, blocks, { runId, replies, ...extra } = {}) =>
    world.insert("messages", {
      id: `${thread}-${seq}`,
      threadId: thread,
      seq,
      role: "bot",
      blocks: JSON.stringify(blocks),
      createdAt: ago(1 - seq / 1_000),
      ...(runId && { runId: world.id(runId) }),
      ...(replies !== undefined && { replyToMessageId: `${thread}-${replies}` }),
      ...extra,
    });
  const state = (thread, person, extra) =>
    world.insert("thread_reads", {
      threadId: id(thread),
      userId: world.id(person),
      spaceId: world.id("home"),
      ...extra,
    });
  const computer = (name, scope) =>
    world.insert("computers", {
      id: id(`computer-${name}`),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      kind: "docker",
      scope,
      scopeKey: id(name),
      homeKey: id(name),
      updatedAt: new Date(),
    });
  for (const scope of ["team", "dedicated", "member"]) await computer(scope, scope);
  let position = 0;
  const bot = async (name, person = "ann", extra = {}) => {
    position += 1;
    await world.bot(`roster-${name}`, person, "home", { position, ...extra });
    if (extra.conversationMode !== "private")
      await world.thread(`roster-${name}`, `roster-${name}`, { userId: world.id(person) });
  };
  await bot("runs");
  await world.run("roster-run-peer", "roster-runs", "roster-runs", "ann", {
    trigger: "bot_message",
  });
  await world.run("roster-run-background", "roster-runs", "roster-runs", "ann", {
    trigger: "tickets",
    status: "running",
  });
  for (const [name, messages] of Object.entries(CHATS)) {
    await bot(name, name.length % 2 ? "ann" : "bob");
    for (const [seq, [blocks, extra]] of messages.entries())
      await message(id(name), seq, blocks, extra);
  }
  for (const [name, statuses] of Object.entries(RUNS)) {
    await bot(name);
    for (const [index, status] of statuses.entries())
      await world.run(`roster-${name}-${index}`, `roster-${name}`, `roster-${name}`, "ann", {
        status,
        createdAt: ago(2 - index / 10),
      });
  }
  await bot("helped");
  await world.run("roster-helper", "roster-helped", "roster-helped", "ann", {
    status: "running",
    trigger: "helper",
  });
  await bot("settings", "bob", {
    pinned: true,
    computerId: id("computer-dedicated"),
    avatarSet: "gone",
    avatarSetPinned: true,
    notifyOnFinish: false,
    description: "d",
    instructions: "Long instructions",
    instructionHistory: JSON.stringify([
      { id: "1", instructions: "i", reason: "r", createdAt: "2026-01-01", more: 1 },
    ]),
    modelProvider: "azure-openai-responses",
    modelId: "m",
    thinkingLevel: "high",
    replyMode: "messages",
    disabledBuiltinTools: [" skill_create ", "skill_update", "", "unknown_tool", "post_to_group"],
    webhookSecretId: "s",
    spawnKey: id("spawn"),
    memoryScope: "shared",
    speakInExternalMeetings: true,
  });
  await bot("birds", "ann", {
    avatarSet: "birds",
    avatarSetPinned: true,
    computerId: id("computer-member"),
    spaceRole: "user",
  });
  await bot("team", "ann", { computerId: id("computer-team"), webhookSecretId: "" });
  await state("settings", "ann", { unread: true, muted: false, snoozedUntil: ago(-2) });
  await state("plain", "bob", { muted: true, snoozedUntil: ago(2) });
  await bot("private", "ann", { conversationMode: "private" });
  await world.thread("roster-old-shared", "roster-private");
  await world.insert("threads", {
    id: id("anns"),
    spaceId: world.id("home"),
    memberBotId: id("private"),
    memberUserId: world.id("ann"),
    userId: world.id("ann"),
  });
  await message(id("anns"), 0, [text("Only for Ann")]);
  await message(id("old-shared"), 0, [text("From before")]);
  await world.run("roster-private", "roster-private", "roster-anns", "ann", { status: "running" });
  await world.run("roster-shared", "roster-private", "roster-old-shared", "ann", {
    status: "waiting_input",
  });
  await bot("restricted", "ann", { access: "selected" });
  await bot("editable", "ann", { access: "selected" });
  await bot("usable", "ann", { access: "selected", conversationMode: "private" });
  for (const [name, role] of [
    ["editable", "editor"],
    ["usable", "user"],
  ])
    await world.insert("bot_members", {
      spaceId: world.id("home"),
      botId: id(name),
      userId: world.id("bob"),
      role,
    });
  await bot("archived", "bob", { archivedAt: ago(1), instructions: "Hidden from the list" });
  await message(id("archived"), 0, [text("Still here")]);

  const ringing = (extra = {}) => ({
    kind: "call_request",
    callId: "c1",
    reason: "News",
    opening: "Hello",
    status: "ringing",
    expiresAt: new Date(NOW + 1_200_000).toISOString().replace(/\.\d+Z/, ".000Z"),
    ...extra,
  });
  const rings = async (name, block, extra) => {
    await bot(name);
    await message(id(name), 0, [block], {
      clientNonce: "call:c1:request",
      createdAt: new Date(),
      ...extra,
    });
  };
  await rings("rings", ringing());
  await rings("answered", ringing({ status: "accepted" }));
  await rings("rang", ringing(), { createdAt: new Date(Date.now() - 60_000) });
  await rings("expired", ringing({ expiresAt: "2026-01-01T00:00:00Z" }));

  const group = async (name, members, extra = {}, messages = []) => {
    await world.insert("chat_groups", {
      id: id(name),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      name,
      updatedAt: ago(9 - position / 100),
      ...extra,
    });
    position += 1;
    for (const [index, member] of members.entries())
      await world.insert("chat_group_members", {
        id: id(`${name}-${member}`),
        groupId: id(name),
        botId: id(member),
        createdAt: ago(3 - index),
      });
    await world.insert("threads", {
      id: id(name),
      spaceId: world.id("home"),
      groupId: id(name),
      userId: world.id("ann"),
    });
    for (const [seq, blocks] of messages.entries()) await message(id(name), seq, blocks);
  };
  await group("team chat", ["waiting", "plain", "runs"], {}, [
    [text("# Plan")],
    [{ kind: "voice_call", callId: "c", status: "ended" }],
  ]);
  await group("pinned", ["queued", "archived", "private"], { pinned: true });
  await group("small", ["plain", "archived"], {}, [[text("Left alone")]]);
  await group("closed", ["plain", "queued"], { archivedAt: ago(1) }, [
    [{ kind: "delivery" }, text("Not shown")],
  ]);
  await group("empty group", []);
  await group("elsewhere", ["plain", "queued"], { spaceId: world.id("paused") });
  await state("team chat", "bob", { unread: true, muted: true });
  await state("pinned", "bob", { unread: true });
}

const call = (path, as, input, extra = {}) => ({
  call: path,
  as,
  name: `${path} ${as} ${JSON.stringify(input) ?? ""}`,
  input,
  ...extra,
});
const one = (path, as, key, name) =>
  call(path, as, (world) => ({ [key]: world.id(`roster-${name}`) }), {
    name: `${path} ${as} ${name}`,
  });
const make = (as, name, ...bots) =>
  call(
    "groups/create",
    as,
    (world) => ({ name, botIds: bots.map((bot) => world.id(`roster-${bot}`)) }),
    { name: `groups/create ${as} ${name} ${bots}` },
  );

export const steps = [
  call("bots/list", "ann"),
  call("bots/list", "bob"),
  call("bots/list", "bob"),
  call("bots/list", "cat"),
  call("bots/listArchived", "ann"),
  call("bots/listArchived", "bob"),
  ..."plain settings birds private usable restricted editable rings archived none"
    .split(" ")
    .flatMap((name) => ["ann", "bob"].map((as) => one("bots/get", as, "botId", name))),
  call("groups/list", "ann"),
  call("groups/list", "bob"),
  call("groups/list", "cat"),
  call("groups/listArchived", "ann"),
  ..."pinned closed elsewhere none"
    .split(" ")
    .map((name) => one("groups/exists", "ann", "groupId", name)),
  one("groups/exists", "cat", "groupId", "pinned"),
  make("bob", " Ours \u202e ", "queued", "plain", "leased"),
  make("ann", "\u00b7", "plain", "private"),
  make("ann", "Same", "plain", "plain"),
  make("ann", "Alone", "plain"),
  make("ann", "Closed", "plain", "archived"),
  make("bob", "Unseen", "plain", "restricted"),
  make("ann", "Restricted", "plain", "restricted"),
  make("cat", "Another Space", "plain", "queued"),
  ..."pinned closed small none"
    .split(" ")
    .map((name) => one("groups/duplicate", "ann", "groupId", name)),
  one("groups/duplicate", "ann", "groupId", "team chat"),
  call("groups/list", "ann"),
];

export const tables = ["chat_groups", "threads"];
export const queries = {
  chat_group_members: `SELECT jsonb_build_object('group', g."name", 'bot', m."botId", 'at',
      m."createdAt" - min(m."createdAt") OVER (PARTITION BY g."id")) AS row
    FROM "chat_group_members" m JOIN "chat_groups" g ON g."id" = m."groupId" WHERE g."spaceId" LIKE $1`,
};
