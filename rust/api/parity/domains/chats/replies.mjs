// What people add to a chat while its bot may be at work: follow-ups, emoji, retries, and pictures
// they take back from the model.
import { file, received, text } from "../../blocks.mjs";
import { asking, atWork, bot, card, chats, run, said, waiting } from "../../chats.mjs";
import { ago, DAY, NOW } from "../../world.mjs";
import { choice, connect, key } from "../models/models.mjs";

const picture = (artifactId, extra = {}) => ({ ...file("a.png", "image"), artifactId, ...extra });
const HI = said("rea", text("Hi"));
const HELLO = bot(text("Hello"));
const failed = (extra = {}) => ({
  messages: [HI],
  runs: { run: { status: "failed", source: 0, error: "It broke", ...extra } },
  events: [["run", "run.failed", { retryable: true }]],
});
const WORK = atWork("rea", "ren");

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
  ...WORK,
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

  ...asking("rea", "ren"),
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
    ...waiting([HI], card("Shall I?")),
    messages: [HI, bot(card("Shall I?"), { run: "run", of: "idle" })],
    runs: { run: run("waiting_input", { of: "idle" }) },
    group: ["own", "idle"],
  },
  archived: { owner: { archivedAt: ago(1) }, messages: [HI, HELLO] },
};
const { named, seed: add, step } = chats({ space: "replies", owner: "rea", all: CHATS });

export async function seed(world) {
  await world.person("rea");
  await world.person("ren");
  await world.organization("replies-org", { rea: "owner", ren: "member" });
  await world.space("replies", "replies-org", ["rea", "ren"], { isDefault: true });
  await world.session("rea", "rea", "replies-org");
  await world.session("ren", "ren", "replies-org");
  await connect(world, "rea", ["openai", key()], 0);
  await connect(world, "ren", ["openai", key()], 0);
  await choice(world, "rea", { provider: "openai", modelId: "gpt-6-luna", credentialId: 0 });
  const sealed = await add(world);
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
      spaceId: world.id("replies"),
      unread,
      lastReadSeq,
    });
  world.seal(sealed);
}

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
const BUSY = Object.keys(WORK);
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

export { queries, requests, tables } from "../../chats.mjs";
