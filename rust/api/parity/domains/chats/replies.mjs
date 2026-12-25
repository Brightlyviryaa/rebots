// What people add to a chat while its bot may be at work: follow-ups, emoji, retries, and pictures
// they take back from the model.
import { ALLOW, ask, file, received, text } from "../../blocks.mjs";
import { ago, DAY, NOW } from "../../world.mjs";
import { choice, connect, key, within } from "../models/models.mjs";

const json = (value) => JSON.stringify(value);
const picture = (artifactId, extra = {}) => ({ ...file("a.png", "image"), artifactId, ...extra });
const YES_NO = [
  { id: "yes", label: "Go on" },
  { id: "x", label: " No " },
];
const card = (words, extra) => ask(words, { status: "pending", ...extra });
const choices = (actions) => json({ v: 1, kind: "choice_ask_v1", actions });

const said = (person, blocks, extra) => [person, [blocks].flat(), extra];
const bot = (blocks, extra) => ["bot", [blocks].flat(), extra];
const HI = said("rea", text("Hi"));
const HELLO = bot(text("Hello"));
/** A question of a run that waits for its answer. */
const waits = (block, run = {}, before = [HI]) => ({
  messages: [...before, bot(block, { run: "run" })],
  runs: { run: { status: "waiting_input", ...run } },
});
const failed = (extra = {}) => ({
  messages: [HI],
  runs: { run: { status: "failed", source: 0, error: "It broke", ...extra } },
  events: [["run", "run.failed", { retryable: true }]],
});
const working = (runs, extra = {}) => ({ messages: [HI], runs, ...extra });
const run = (status, extra) => ({ status, ...extra });

/** Each chat with a bot of its own, unless `group` names bots of others. */
const CHATS = {
  idle: {},
  greeted: { messages: [HI, HELLO] },
  nonces: {
    messages: [
      said("rea", text("Before"), { clientNonce: "kept" }),
      said("rea", text("Ran"), { clientNonce: "ran", run: "run" }),
      said("rea", text("Joined"), { clientNonce: "joined", run: "run" }),
    ],
    runs: { run: run("completed", { source: 1 }), again: run("queued", { source: 1 }) },
    pruned: "gone",
  },
  own: working({ run: run("running") }),
  queued: working({ run: run("queued", { trigger: "reaction" }) }),
  others: working({ run: run("running", { person: "ren" }) }),
  routine: working({ run: run("running", { trigger: "routine" }) }),
  beside: working({ run: run("running", { trigger: "routine", routine: false }) }),
  within: working({ run: run("leased", { trigger: "routine", routine: true }) }),
  intro: working({ run: run("running", { trigger: "created" }) }),
  screen: working({ run: run("waiting_takeover") }),
  "screen of ren": working({ run: run("waiting_takeover", { person: "ren" }) }),
  "screen of routine": working({ run: run("waiting_takeover", { trigger: "routine" }) }),
  asking: waits(card("Which?")),
  several: working({
    one: run("running", { trigger: "webhook" }),
    two: run("running", { person: "ren" }),
    three: run("queued", { trigger: "messaging" }),
  }),
  "several of ren": working({
    one: run("running", { trigger: "tickets" }),
    two: run("running", { person: "ren" }),
  }),
  private: { owner: { conversationMode: "private" }, member: "rea", messages: [HI, HELLO] },
  side: { side: true },
  taught: { lesson: "rea" },
  "taught by ren": { lesson: "ren" },
  "taught in private": { owner: { conversationMode: "private" }, member: "rea", lesson: "ren" },
  "own model": {
    messages: [HI, HELLO],
    owner: { modelProvider: "openai", modelId: "gpt-6-luna" },
  },
  "other model": {
    messages: [HI, HELLO],
    owner: { modelProvider: "groq", modelId: "gpt-6-luna" },
  },
  "no model": { messages: [HI, HELLO], owner: { modelProvider: "openai", modelId: " null " } },
  "sealed chat": {
    messages: [said("rea", [text("Look"), picture("a")])],
    sealed: ["messages"],
  },

  pictures: {
    messages: [
      said("rea", [text("See"), picture("a"), picture("b"), picture("a", { name: "again.png" })]),
      said("rea", [picture("a", { skipModel: true })]),
      said("rea", [picture("a", { skipModel: true }), picture("a")]),
      said("rea", [file("a.txt")]),
      said("rea", [{ kind: "image", artifactId: "a" }, picture("a")]),
      said("rea", [picture("a"), { kind: "later", x: 1 }, "lost"]),
      said("rea", [picture("a", { imageHandling: "confirm", more: 1 })]),
      said("ren", [picture("a")]),
      bot([picture("a")]),
      said("rea", [picture("a", { skipModel: "yes" })]),
      said("rea", [picture("a", { skipModel: false })]),
    ],
  },

  failed: failed(),
  "failed and linked": { ...failed(), messages: [[...HI.slice(0, 2), { run: "run" }]] },
  "failed with a model": failed({
    modelPinned: true,
    modelProvider: "openai",
    modelId: "gpt-6-luna",
    thinkingLevel: "low",
    groupReplyOptional: true,
  }),
  "failed with a level": failed({ modelProvider: "openai", modelId: "a", thinkingLevel: "low" }),
  "failed for good": { ...failed(), events: [["run", "run.failed", {}]] },
  "failed silently": { ...failed(), events: [] },
  "failed oddly": { ...failed(), events: [["run", "run.failed", { retryable: "yes" }]] },
  "failed for ren": { ...failed({ person: "ren" }), messages: [said("ren", text("Hi"))] },
  "failed by itself": failed({ trigger: "routine" }),
  "failed reaction": failed({ trigger: "reaction" }),
  completed: failed({ status: "completed" }),
  "failed before": { ...failed(), messages: [HI, said("ren", text("Then this"))] },
  "failed before peers": { ...failed(), messages: [HI, ["user", [received("Saved")]]] },
  "failed and busy": {
    ...failed(),
    runs: { ...failed().runs, other: run("waiting_input", { person: "ren" }) },
  },
  "failed and retried": {
    ...failed(),
    runs: { ...failed().runs, other: run("completed", { retry: "run" }) },
  },
  "failed and left": {
    ...failed(),
    runs: { ...failed().runs, other: run("cancelled", { retry: "run" }) },
  },
  "failed and retried by ren": {
    ...failed(),
    runs: { ...failed().runs, other: run("queued", { retry: "run", person: "ren" }) },
  },
  "failed and taught": { ...failed(), lesson: "rea" },
  "failed in secret": { ...failed(), sealed: ["messages", "runs"] },

  fresh: { messages: [HI, HELLO] },
  "fresh private": { owner: { conversationMode: "private" }, member: "rea", messages: [HI, HELLO] },
  "older message": { messages: [HI, HELLO, bot(text("Another"))] },
  "after emoji": {
    messages: [
      HI,
      HELLO,
      said("ren", text("🎉"), { reply: 1 }),
      said("rea", text("👍"), { reply: 1 }),
    ],
  },
  "after words": { messages: [HI, HELLO, said("ren", text("🎉"))] },
  "after something unread": {
    messages: [HI, HELLO, said("ren", [text("🎉"), "lost"], { reply: 1 })],
  },
  "after many emoji": {
    messages: [
      HI,
      HELLO,
      ...Array.from({ length: 50 }, () => said("ren", text("😮"), { reply: 1 })),
    ],
  },
  "after too many emoji": {
    messages: [
      HI,
      HELLO,
      ...Array.from({ length: 51 }, () => said("ren", text("😮"), { reply: 1 })),
    ],
  },
  "of a bot elsewhere": { messages: [HI, bot(text("Hello"), { of: "idle" })] },
  "of nobody": { messages: [HI, bot(text("Hello"), { botId: null })] },
  "reacted lately": {
    messages: [HI, HELLO],
    runs: { run: run("completed", { trigger: "reaction" }) },
  },
  "reacted and left": {
    messages: [HI, HELLO],
    runs: { run: run("cancelled", { trigger: "reaction" }) },
  },
  "reacted before": {
    messages: [HI, HELLO],
    runs: { run: run("completed", { trigger: "reaction", createdAt: new Date(NOW - DAY) }) },
  },
  "busy since": { messages: [HI, HELLO], runs: { run: run("queued", { person: "ren" }) } },
  "busy beside": {
    messages: [HI, HELLO],
    runs: { run: run("running", { trigger: "routine", routine: false }) },
  },

  asks: waits(card("Shall I?")),
  "asks to decline": waits(card("Shall I?")),
  "asks for more": waits(card("Shall I?")),
  "asks ren": waits(card("Shall I?"), { person: "ren" }),
  "asks with choices": waits(card("Shall I?", { actions: YES_NO }), {
    checkpoint: choices([
      { id: "yes", label: "Do go on" },
      { id: "x", label: "No" },
    ]),
  }),
  "declines by label": waits(card("Shall I?", { actions: YES_NO }), {
    checkpoint: choices([{ id: "other", label: "No" }]),
  }),
  "asks with other choices": waits(card("Shall I?", { actions: [{ id: "a", label: "A" }] }), {
    checkpoint: "quota",
  }),
  "asks to allow": waits(card("Send it?", { approvalEffectId: "effect", actions: ALLOW })),
  "asks for a secret": waits(card("Key?", { input: "secret" })),
  "asks twice": waits([card("First?"), text("and"), card("Second?")]),
  "asks beside others": waits([text("So"), { kind: "later", x: 1 }, "lost", card("Shall I?")]),
  "asked before": {
    messages: [HI, bot(card("Shall I?"), { run: "run" }), bot(text("Well?"), { run: "run" })],
    runs: { run: run("waiting_input") },
  },
  "asked already": waits(card("Shall I?", { status: "answered", answer: "a" })),
  "asks at first": waits(card("Who are you?"), { trigger: "created" }, []),
  "asks after work": {
    ...waits(card("Who are you?"), { trigger: "created" }, []),
    effects: [["done", "send_email", "completed"], ["runtime_checkpoint"]],
  },
  "asks after more work": {
    ...waits(card("Who are you?"), { trigger: "created" }, []),
    effects: [
      ["done", "send_email", "completed"],
      ["more", "web", "failed"],
    ],
  },
  "asks after a turn": {
    ...waits(card("Who are you?"), { trigger: "created" }, []),
    effects: [["runtime_checkpoint"]],
  },
  "asks in a routine": waits(card(" Go on?\n"), { trigger: "routine", prompt: " Check it. " }),
  "asks in a blank routine": waits(card("Go on?"), { trigger: "routine", prompt: " " }),
  "asks in a routine with choices": waits(card("Go on?", { actions: YES_NO }), {
    trigger: "webhook",
    prompt: "Check it.",
  }),
  "checks in": waits(card("Go on?"), {
    trigger: "routine",
    clientNonce: "strategic-initiative:",
    prompt: "Say hello",
  }),
  "asks in secret": { ...waits(card("Shall I?")), sealed: ["messages", "runs"] },
  "asks while another runs": {
    ...waits(card("Shall I?")),
    runs: { run: run("waiting_input"), other: run("running") },
  },
  "takes the screen": {
    messages: [HI, bot(text("Yours"), { run: "run" })],
    runs: { run: run("waiting_takeover") },
  },
  "takes the screen for ren": {
    messages: [HI, bot(text("Yours"), { run: "run" })],
    runs: { run: run("waiting_takeover", { person: "ren" }) },
  },
  "takes the screen beside others": {
    messages: [HI, bot(text("Yours"), { run: "run" })],
    runs: { run: run("waiting_takeover"), other: run("queued") },
  },
  "gave the screen back": {
    messages: [
      HI,
      bot(text("Yours"), { run: "run" }),
      said("rea", text("👍"), { reply: 1, clientNonce: "saved", run: "run" }),
    ],
    runs: { run: run("waiting_takeover") },
    steering: [[2, "run"]],
  },

  "in a group": {
    group: ["idle", "greeted"],
    messages: [HI, bot(text("Hello"), { of: "greeted" })],
  },
  "in a busy group": {
    group: ["own", "idle"],
    messages: [HI],
    runs: { run: run("running", { of: "own" }) },
  },
  "in a group of ren": {
    group: ["own", "idle"],
    messages: [HI],
    runs: { run: run("running", { of: "own", person: "ren" }) },
  },
  "in a group beside": {
    group: ["own", "idle"],
    messages: [HI, bot(text("Hello"), { of: "idle" })],
    runs: { run: run("running", { of: "own", trigger: "routine", routine: false }) },
  },
  "in a group that lost its first": { group: ["archived", "own", "idle"], messages: [HI] },
  "in an archived group": { group: ["own", "idle"], owner: { archivedAt: ago(1) } },
  "in a small group": { group: ["archived", "idle"] },
  "in a group that failed": {
    ...failed({ of: "idle", groupReplyOptional: true }),
    group: ["own", "idle"],
  },
  "in a group that it left": {
    ...failed({ of: "greeted" }),
    group: ["own", "idle"],
  },
  "in a group that it left since": {
    ...failed({ of: "greeted" }),
    runs: {
      ...failed({ of: "greeted" }).runs,
      other: run("queued", { of: "greeted", retry: "run" }),
    },
    group: ["own", "idle"],
  },
  "in a group that asks": {
    ...waits(card("Shall I?")),
    messages: [HI, bot(card("Shall I?"), { run: "run", of: "idle" })],
    runs: { run: run("waiting_input", { of: "idle" }) },
    group: ["own", "idle"],
  },
  archived: { owner: { archivedAt: ago(1) }, messages: [HI, HELLO] },
};
const named = (name) => `replies-${name.replaceAll(" ", "-")}`;
const SPACE = "replies";
let place = 0;

async function chat(world, name, chat) {
  const id = named(name);
  const { owner = {}, group, member, side, messages = [], runs = {}, events = [] } = chat;
  const thread = `${id}-chat`;
  const row = (extra) => ({
    id: world.id(thread),
    spaceId: world.id(SPACE),
    userId: world.id("rea"),
    ...extra,
  });
  if (group) {
    await world.insert("chat_groups", {
      id: world.id(id),
      spaceId: world.id(SPACE),
      userId: world.id("rea"),
      name,
      updatedAt: ago(1),
      ...owner,
    });
    for (const [at, of] of group.entries())
      await world.insert("chat_group_members", {
        id: world.id(`${id}-${at}`),
        groupId: world.id(id),
        botId: world.id(named(of)),
        createdAt: new Date(NOW - DAY + at),
      });
    await world.insert("threads", row({ groupId: world.id(id) }));
  } else {
    await world.bot(id, "rea", SPACE, owner);
    const shared = { id: world.id(member ? `${thread}-shared` : thread) };
    await world.insert("threads", row({ ...shared, botId: world.id(id) }));
    if (member)
      await world.insert(
        "threads",
        row({ memberBotId: world.id(id), memberUserId: world.id(member) }),
      );
  }
  const inIt = (of) => named(of ?? group?.[0] ?? name);
  const botOf = (of) => world.id(inIt(of));
  for (const [seq, [role, blocks, extra = {}]] of messages.entries()) {
    const { run, reply, of, ...columns } = extra;
    const person = role !== "bot" && role !== "user" && world.id(role);
    await world.insert("messages", {
      id: world.id(`${id}-${seq}`),
      threadId: world.id(thread),
      seq,
      role: role === "bot" ? "bot" : "user",
      ...(role === "bot" && { botId: botOf(of) }),
      ...(person && { authorUserId: person }),
      ...(run && { runId: world.id(`${id}-${run}`) }),
      ...(reply !== undefined && { replyToMessageId: world.id(`${id}-${reply}`) }),
      blocks: json(blocks),
      createdAt: new Date(NOW - DAY + place++),
      ...columns,
    });
  }
  for (const [
    name,
    { person = "rea", source, retry, of, routine, prompt, ...extra },
  ] of Object.entries(runs)) {
    if (routine !== undefined)
      await world.insert("routines", {
        id: world.id(`${id}-routine`),
        spaceId: world.id(SPACE),
        botId: botOf(of),
        userId: world.id("rea"),
        name: "Work",
        prompt: "Work",
        crons: ["0 9 * * *"],
        inChat: routine,
        updatedAt: ago(1),
      });
    await world.run(`${id}-${name}`, inIt(of), thread, person, {
      spaceId: world.id(SPACE),
      createdAt: new Date(NOW - 20_000 + place++),
      ...(source !== undefined && { sourceMessageId: world.id(`${id}-${source}`) }),
      ...(retry && { retryOfRunId: world.id(`${id}-${retry}`) }),
      ...(routine !== undefined && { routineId: world.id(`${id}-routine`) }),
      ...extra,
    });
    if (prompt !== undefined)
      await world.owner.query(`UPDATE "tasks" SET "prompt" = $2 WHERE "id" = $1`, [
        world.id(`task-${id}-${name}`),
        prompt,
      ]);
  }
  for (const [seq, [run, type, payload]] of events.entries())
    await world.insert("events", {
      id: world.id(`${id}-event-${seq}`),
      spaceId: world.id(SPACE),
      threadId: world.id(thread),
      botId: botOf(),
      runId: world.id(`${id}-${run}`),
      seq,
      type,
      payload: json(payload),
      createdAt: new Date(NOW - DAY + place++),
    });
  for (const [kind, of = kind, status = of] of chat.effects ?? [])
    await world.insert("external_effects", {
      id: world.id(`${id}-effect-${kind}`),
      spaceId: world.id(SPACE),
      runId: world.id(`${id}-run`),
      kind: of,
      status,
      idempotencyKey:
        of === "runtime_checkpoint" ? json([of, world.id(`${id}-run`)]) : world.id(`${id}-${kind}`),
      request: {},
      result: { kept: 1 },
      createdAt: new Date(NOW - DAY + place++),
      updatedAt: ago(1),
    });
  for (const [seq, run] of chat.steering ?? [])
    await world.insert("steering_messages", {
      id: world.id(`${id}-steering-${seq}`),
      messageId: world.id(`${id}-${seq}`),
      botId: world.id(id),
      userId: world.id("rea"),
      runId: world.id(`${id}-${run}`),
    });
  if (chat.pruned)
    await world.insert("pruned_message_nonces", {
      threadId: world.id(thread),
      clientNonce: chat.pruned,
      messageId: "gone",
      seq: 0,
    });
  if (chat.lesson)
    await world.insert("taught_skills", {
      id: world.id(`${id}-lesson`),
      spaceId: world.id(SPACE),
      botId: world.id(id),
      userId: world.id(chat.lesson),
      goal: "Show it",
      status: "recording",
      updatedAt: ago(1),
    });
  if (side)
    await world.insert("messages", {
      id: world.id(`${id}-anchor`),
      threadId: world.id(thread),
      seq: 0,
      role: "bot",
      botId: world.id(id),
      blocks: json([text("Anchor")]),
      createdAt: new Date(NOW - DAY + place++),
    });
  await world.owner.query(
    `UPDATE "threads" SET "nextMessageSeq" = $2, "nextEventSeq" = $3 WHERE "id" = $1`,
    [world.id(thread), messages.length + (side ? 1 : 0), events.length],
  );
  if (side)
    await world.insert("threads", {
      ...row({ id: world.id(`${id}-beside`) }),
      memberUserId: world.id("rea"),
      sideChatOfMessageId: world.id(`${id}-anchor`),
    });
  const sealed = {
    messages: messages.map((_, seq) => ["message", `${id}-${seq}`, ["blocks"]]),
    runs: Object.keys(runs).map((name) => ["task", `task-${id}-${name}`, ["prompt"]]),
  };
  return (chat.sealed ?? []).flatMap((part) => sealed[part]);
}

export async function seed(world) {
  await world.person("rea");
  await world.person("ren");
  await world.organization("replies-org", { rea: "owner", ren: "member" });
  await world.space(SPACE, "replies-org", ["rea", "ren"], { isDefault: true });
  await world.session("rea", "rea", "replies-org");
  await world.session("ren", "ren", "replies-org");
  await connect(world, "rea", ["openai", key()], 0);
  await connect(world, "ren", ["openai", key()], 0);
  await choice(world, "rea", { provider: "openai", modelId: "gpt-6-luna", credentialId: 0 });
  place = 0;
  const sealed = [];
  const all = Object.entries(CHATS);
  for (const [name, it] of all.filter(([, { group }]) => !group))
    sealed.push(...(await chat(world, name, it)));
  for (const [name, it] of all.filter(([, { group }]) => group))
    sealed.push(...(await chat(world, name, it)));
  // Those who read the chats before, and one who never did.
  for (const [name, person, lastReadSeq, unread] of [
    ["idle", "rea", -1, false],
    ["idle", "ren", -1, false],
    ["greeted", "rea", 9, true],
    ["private", "rea", 0, true],
  ])
    await world.insert("thread_reads", {
      threadId: world.id(`${named(name)}-chat`),
      userId: world.id(person),
      spaceId: world.id(SPACE),
      unread,
      lastReadSeq,
    });
  world.seal(sealed);
}

const target = (world, name) => {
  const id = world.id(named(name));
  return CHATS[name]?.group ? { groupId: id } : { botId: id };
};
const step = (call, name, input, { as = "rea", ...extra } = {}) => ({
  call,
  name: [call, name, as, extra.name ?? ""].join(" "),
  as,
  input: (world) => ({ ...target(world, name), ...input(world) }),
  ...Object.fromEntries(Object.entries(extra).filter(([key]) => key !== "name")),
});
const say = (name, given = {}, extra = {}) => {
  const input = typeof given === "function" ? given : () => given;
  return step("threads/followUp", name, (world) => ({ text: "And this", ...input(world) }), extra);
};
const nonce = (clientNonce, more = {}) => ({ clientNonce, ...more });
let emoji = 0;
const react = (name, seq, reaction = "👍", { clientNonce, ...extra } = {}) => {
  emoji += 1;
  const given = clientNonce ?? `emoji-${emoji}`;
  const input = (world) => ({
    messageId: world.id(`${named(name)}-${seq}`),
    reaction,
    clientNonce: given,
  });
  return step("threads/react", name, input, { name: `${seq} ${reaction} ${given}`, ...extra });
};
const retry = (name, run = "run", extra = {}) =>
  step("threads/retry", name, (world) => ({ runId: world.id(`${named(name)}-${run}`) }), {
    name: run,
    ...extra,
  });
const skip = (name, seq, artifactId = "a", extra = {}) =>
  step(
    "threads/skipImage",
    name,
    (world) => ({ messageId: world.id(`${named(name)}-${seq}`), artifactId }),
    { name: `${seq} ${artifactId}`, ...extra },
  );
const REN = { as: "ren" };
const BUSY = [
  ...["own", "queued", "others", "routine", "beside", "within", "intro", "screen"],
  ...["screen of ren", "screen of routine", "asking", "several", "several of ren"],
];
const GROUPS = Object.keys(CHATS).filter(
  (name) => CHATS[name].group && !/that (asks|failed|it left)/.test(name),
);
const FAILED = Object.keys(CHATS).filter((name) => CHATS[name].events);
const EMOJI = [
  ...[
    "fresh",
    "fresh private",
    "older message",
    "after emoji",
    "after words",
    "after something unread",
  ],
  ...["after many emoji", "after too many emoji", "of a bot elsewhere", "of nobody"],
  ...["reacted lately", "reacted and left", "reacted before", "busy since", "busy beside"],
];
const MODELS = ["own model", "other model", "no model"];
const ASKS = Object.keys(CHATS).filter((name) => /^(asks|asked|declines|checks)/.test(name));
const HANDED = { native: false };

export const steps = [
  ...[...BUSY, "archived"].flatMap((name) => [say(name), say(name, { text: "Too" }, REN)]),
  say("idle"),
  say("idle", { text: "Now" }),
  say("idle", { text: "\n Half of \u0000 this \u202e " }, REN),
  say("idle", { text: "" }),
  say("idle", nonce("")),
  say("greeted", nonce("one")),
  say("greeted", nonce("one", { text: "Once more" })),
  say("greeted", nonce("one"), REN),
  say("greeted", nonce("call:abc:2")),
  say("greeted", nonce("call::2")),
  say("greeted", nonce("call:a:b:2")),
  say("greeted", nonce("n".repeat(200))),
  say("greeted", nonce("n".repeat(201))),
  ...["kept", "ran", "joined", "gone", "new"].map((name) => say("nonces", nonce(name))),
  say("private"),
  say("private", {}, REN),
  say("side"),
  say("side", (world) => ({ sideThreadId: world.id(`${named("side")}-beside`) })),
  say("side", (world) => ({ sideThreadId: world.id(`${named("side")}-beside`) }), REN),
  say("side", (world) => ({ expectedThreadId: world.id(`${named("side")}-chat`) })),
  say("side", { expectedThreadId: "another" }),
  ...["taught", "taught by ren", "taught in private"].flatMap((name) => [
    say(name),
    react(name, 0),
  ]),
  ...GROUPS.flatMap((name) => [say(name), say(name, { text: "Too" }, REN)]),
  say("in a group", nonce("one")),
  say("in a group", nonce("one")),
  say("missing"),
  say("idle", {}, { as: "cat" }),

  ...CHATS.pictures.messages.map((_, seq) => skip("pictures", seq)),
  skip("pictures", 0),
  skip("pictures", 0, "b"),
  skip("pictures", 0, "c"),
  skip("pictures", 7, "a", REN),
  skip("pictures", 99),
  skip("sealed chat", 0),
  skip("sealed chat", 0),
  skip("archived", 0),
  skip("in a group", 0),

  ...FAILED.flatMap((name) => [
    retry(name),
    ...(CHATS[name].runs.other ? [retry(name, "other")] : []),
    retry(name, "run", { name: "again" }),
    retry(name, "run", REN),
  ]),
  retry("failed", "missing"),
  step("threads/retry", "failed", (world) => ({ runId: world.id(`${named("completed")}-run`) }), {
    name: "of another chat",
  }),
  step("threads/retry", "greeted", (world) => ({ runId: world.id(`${named("failed")}-run`) }), {
    name: "of a retried one in another chat",
  }),

  ...EMOJI.flatMap((name) => [
    react(name, 1, "❤️"),
    ...(CHATS[name].messages.length > 2 ? [react(name, 2)] : []),
    react(name, 1, "😂", REN),
    react(name, 0),
  ]),
  ...MODELS.flatMap((name) => [react(name, 1, "🎉", REN), react(name, 1)]),
  react("greeted", 1, "👍", { clientNonce: "one" }),
  react("greeted", 1, "👍", { clientNonce: "twice" }),
  react("greeted", 1, "👎", { clientNonce: "twice" }),
  react("greeted", 1, "🙂"),
  react("greeted", 99),
  ...ASKS.flatMap((name) => {
    const last = CHATS[name].messages.findLastIndex(([, blocks]) =>
      blocks.some((block) => block.kind === "ask"),
    );
    return [
      react(name, last, "👍", REN),
      react(name, last, /decline|for more/.test(name) ? "👎" : "👍"),
      react(name, last, "👍", { name: "again" }),
    ];
  }),
  react("asks for more", 1, "🎉"),
  react("takes the screen", 1, "👎"),
  react("takes the screen", 0),
  react("takes the screen", 1, "👍", HANDED),
  react("takes the screen for ren", 1),
  react("takes the screen beside others", 1),
  react("gave the screen back", 1, "👍", { clientNonce: "saved", ...HANDED }),
  react("in a group", 1),
  react("in a group", 1, "👍", REN),
  react("in a group", 0),
  react("in a group that asks", 1),
  react("in a group beside", 1),
  react("in a small group", 0),
];

export const tables = ["runs", "tasks", "external_effects"];
const OF = `JOIN "threads" AS chat ON chat."id" = m."threadId" WHERE chat."spaceId" LIKE $1`;
export const queries = {
  // What was drawn is told apart by what it belongs to.
  messages: `SELECT to_jsonb(m) - 'id' - 'blocks' - 'runId' - 'searchTokens' || jsonb_build_object(
      'tokens', cardinality(m."searchTokens"), 'run', (SELECT jsonb_build_array(run."trigger", run."status",
        run."sourceMessageId" = m."id", run."clientNonce" = 'send:' || m."id", run."userId", run."createdAt")
        FROM "runs" AS run WHERE run."id" = m."runId")) AS row FROM "messages" AS m ${OF}`,
  events: `SELECT to_jsonb(m) - 'id' - 'payload' - 'runId' || jsonb_build_object('run',
      (SELECT jsonb_build_array(run."trigger", run."status", run."userId", run."createdAt") FROM "runs" AS run
        WHERE run."id" = m."runId")) AS row FROM "events" AS m WHERE m."spaceId" LIKE $1`,
  steering: `SELECT to_jsonb(m) - 'id' - 'messageId' || jsonb_build_object('seq', said."seq", 'chat', said."threadId")
      AS row FROM "steering_messages" AS m JOIN "messages" AS said ON said."id" = m."messageId"
      WHERE m."botId" LIKE $1`,
  chats: `SELECT to_jsonb(m) AS row FROM "threads" AS m WHERE m."spaceId" LIKE $1`,
  reads: `SELECT to_jsonb(m) AS row FROM "thread_reads" AS m WHERE m."spaceId" LIKE $1`,
  groups: `SELECT to_jsonb(m) AS row FROM "chat_groups" AS m WHERE m."spaceId" LIKE $1`,
};
export const requests = (world) => [
  world.open("message", "blocks"),
  world.open("event", "payload"),
  world.open("task", "prompt"),
];
