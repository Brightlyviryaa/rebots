import { ask, received, text } from "../../blocks.mjs";
import { ago, NOW } from "../../world.mjs";
import { within } from "../models/models.mjs";

/** The same draw for the same seed. */
function dice(seed) {
  let state = seed * 2654435761;
  const next = () => {
    state = (Math.imul(state ^ (state >>> 15), 2246822519) + 0x6d2b79f5) | 0;
    return ((state ^ (state >>> 13)) >>> 0) / 2 ** 32;
  };
  for (let index = 0; index < 5; index += 1) next();
  return {
    often: (share) => next() < share,
    pick: (items) => items[Math.floor(next() * items.length)],
  };
}

const DRAWN = 260;
const WAITING = ["waiting_input", "waiting_takeover"];
const STATUSES = [...WAITING, ...WAITING, "queued", "leased", "running"];
const ENDED = ["completed", "failed", "failed", "cancelled"];
const TRIGGERS = [
  ...["user", "user", "user", "routine", "routine", "bot_message", "bot_message", "bot_message"],
  ...["created", "call_end", "tickets", "helper", "helper_result", "webhook", "follow_up"],
];
const PROMPTS = [
  "Hello",
  "  Plan\n\n my   week\u00a0now ",
  `${"word ".repeat(40)}`,
  `${"x".repeat(118)}😀 and more`,
  `${"x".repeat(120)}`,
  "",
];
const MESSAGES = [
  [received("**Done** with [it](https://e.example)", { intent: "result" })],
  [received("Look", { intent: "request", fromBotName: "" })],
  [text("Before"), received("  ", { intent: "status" })],
  [received("Look", { fromBotName: "c123456789012345678901234", intent: "fyi" })],
  [received(`${"long ".repeat(50)}`, { intent: "question", fromBotName: " Ada " })],
  [text("Nothing of a bot")],
  [received("Lost"), { no: "kind" }],
  [received("Lost", { intent: "never" })],
  { kind: "text" },
  null,
];
const CARDS = [
  [ask("Which?")],
  [text("Waiting"), ask("Which?")],
  [ask("Which?", { status: "answered", answer: "x" })],
  [ask("Which?", { status: "answered" }), ask("Now?")],
  [ask(3)],
  [{ kind: "computer", state: "Needs you", label: "Browser" }],
  [{ kind: "computer", state: "Done" }],
  [text("No card")],
  [{ no: "kind" }, ask("Beside")],
];

const named = (name) => `runs-${name}`;
/** Chats by who may see them, and how. */
const BOTS = {
  open: ["ann"],
  quiet: ["ann", { notifyOnFinish: false }],
  bobs: ["bob"],
  hidden: ["bob", { access: "selected" }],
  let: ["bob", { access: "selected" }],
  private: ["ann", { conversationMode: "private" }],
  "private-quiet": ["bob", { conversationMode: "private", notifyOnFinish: false }],
  old: ["ann", { archivedAt: ago(1) }],
};

export async function seed(world) {
  const roll = dice(11);
  const chats = [];
  const home = { spaceId: world.id("home") };
  for (const [name, [person, extra]] of Object.entries(BOTS)) {
    await world.bot(named(name), person, "home", extra);
    await world.thread(named(`${name}-chat`), named(name), { userId: world.id(person) });
    chats.push([name, `${name}-chat`]);
    for (const member of ["ann", "bob"]) {
      await world.insert("threads", {
        id: world.id(named(`${name}-${member}`)),
        ...home,
        memberBotId: world.id(named(name)),
        memberUserId: world.id(member),
        userId: world.id(member),
      });
      chats.push([name, `${name}-${member}`]);
    }
    await world.insert("external_conversations", {
      id: world.id(named(`${name}-external`)),
      provider: "slack",
      workspaceId: world.id("W1"),
      externalKey: world.id(name),
      conversationId: name,
      ...home,
      botId: world.id(named(name)),
      userId: world.id("ann"),
      updatedAt: ago(1),
    });
    await world.insert("threads", {
      id: world.id(named(`${name}-external-chat`)),
      ...home,
      externalConversationId: world.id(named(`${name}-external`)),
      userId: world.id("ann"),
    });
    chats.push([name, `${name}-external-chat`]);
  }
  await world.insert("bot_members", {
    ...home,
    botId: world.id(named("let")),
    userId: world.id("ann"),
  });
  for (const name of ["one", "two"]) {
    await world.insert("chat_groups", {
      id: world.id(named(name)),
      ...home,
      userId: world.id("ann"),
      name: `Group ${name}`,
      updatedAt: ago(1),
    });
    await world.insert("threads", {
      id: world.id(named(`${name}-chat`)),
      ...home,
      groupId: world.id(named(name)),
      userId: world.id("ann"),
    });
    chats.push(["open", `${name}-chat`], ["quiet", `${name}-chat`]);
  }
  for (const notify of [true, false])
    await world.insert("routines", {
      id: world.id(named(`routine-${notify}`)),
      ...home,
      botId: world.id(named("open")),
      userId: world.id("ann"),
      name: "Every morning",
      prompt: "Hello",
      crons: ["0 9 * * *"],
      timezone: "UTC",
      notify,
      updatedAt: ago(1),
    });
  for (const [, chat] of new Map(chats.map((entry) => [entry[1], entry])).values())
    for (const person of ["ann", "bob"])
      if (roll.often(0.7))
        await world.insert("thread_reads", {
          threadId: world.id(named(chat)),
          userId: world.id(person),
          ...home,
          lastReadSeq: roll.pick([0, 20, 200, 2000]),
          unread: roll.often(0.7),
          muted: roll.pick([null, null, true, false]),
        });
  const seqs = new Map();
  const say = async (chat, blocks, extra) => {
    const seq = (seqs.get(chat) ?? 0) + 1;
    seqs.set(chat, seq);
    const id = world.id(named(`${chat}-${seq}`));
    await world.insert("messages", {
      id,
      threadId: world.id(named(chat)),
      seq,
      role: "bot",
      blocks: JSON.stringify(blocks),
      ...extra,
    });
    return id;
  };
  for (let index = 0; index < DRAWN; index += 1) {
    const [bot, chat] = roll.pick(chats);
    const isActive = roll.often(0.5);
    const status = roll.pick(isActive ? STATUSES : ENDED);
    const trigger = roll.pick(TRIGGERS);
    const id = world.id(named(index));
    const blocks = trigger === "bot_message" ? roll.pick(MESSAGES) : null;
    const source = blocks && (await say(chat, blocks, { role: "user" }));
    await world.run(named(index), named(bot), named(chat), roll.pick(["ann", "bob"]), {
      status,
      trigger,
      updatedAt: new Date(NOW - 1000 * roll.pick([1, 2, 3, index + 10])),
      completedAt: isActive ? null : new Date(NOW - 1000 * roll.pick([5, 6, index + 10])),
      sourceMessageId: source,
      browserEgressRoute: roll.pick([null, null, "desktop", "cloud", "other"]),
      routineId: roll.often(0.3) ? world.id(named(`routine-${roll.often(0.5)}`)) : null,
    });
    await world.owner.query(`UPDATE "tasks" SET "prompt" = $2 WHERE "id" = $1`, [
      world.id(`task-${named(index)}`),
      roll.pick(PROMPTS),
    ]);
    if (!WAITING.includes(status)) continue;
    for (let more = roll.pick([0, 1, 1, 2, 3, 60]); more > 0; more -= 1)
      await say(chat, more > 3 ? [text("On it")] : roll.pick(CARDS), {
        runId: id,
        botId: world.id(named(bot)),
      });
  }
  await world.seal([
    ["task", `task-${named(0)}`, ["prompt"]],
    ["task", `task-${named(1)}`, ["prompt"]],
  ]);
  await world.bot(named("away"), "cat", "away");
  const away = { spaceId: world.id("away") };
  await world.thread(named("away"), named("away"), { ...away, userId: world.id("cat") });
  // An answer with a trigger this release does not know is refused.
  await world.run(named("odd"), named("away"), named("away"), "cat", {
    ...away,
    status: "queued",
    trigger: "never",
  });
}

const list = (filter, extra = {}, as = "ann", more = {}) => ({
  call: "runs/list",
  as,
  input: (world) => ({
    filter,
    ...extra,
    ...(extra.chats && {
      chats: Object.fromEntries(
        Object.entries(extra.chats).map(([key, names]) => [
          key,
          names.map((name) => world.id(named(name))),
        ]),
      ),
    }),
  }),
  ...more,
});
const both = (filter, extra) => [list(filter, extra), list(filter, extra, "bob")];

export const steps = [
  ...both("active"),
  ...both("recent"),
  ...["queued", "leased", "running", "waiting_input", "waiting_takeover"].flatMap((status) =>
    both("active", { status }),
  ),
  ...["completed", "failed", "cancelled", "running"].flatMap((status) =>
    both("recent", { status }),
  ),
  list("active", { status: "completed" }),
  list("active", { status: "never" }),
  ...["active", "recent"].flatMap((filter) => [
    ...[...Object.keys(BOTS)].flatMap((bot) =>
      both(filter, { chats: { bots: [bot], groups: [] } }),
    ),
    ...both(filter, { chats: { bots: ["open", "quiet"], groups: ["one"] } }),
    ...both(filter, { chats: { bots: [], groups: ["one", "two"] } }),
    ...both(filter, { chats: { bots: [], groups: [] } }),
  ]),
  list("active", {}, "cat"),
  list("active", {}, "ann", within("away")),
  list("recent", {}, "ann", within("away")),
  list("sideways"),
];

export const tables = [];
