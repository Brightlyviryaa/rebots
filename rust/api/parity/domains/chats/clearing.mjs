// Chats that members empty, with all that hangs on them.
import { text } from "../../blocks.mjs";
import {
  asking,
  atWork,
  bot,
  queries as byChat,
  tables as byOwner,
  requests as byText,
  chats,
  run,
  said,
} from "../../chats.mjs";
import { queries as byComputer, computer, lease } from "../../computers.mjs";
import { remembers } from "../../memory-services.mjs";
import { keep, left } from "../../stored-files.mjs";
import { ago, DAY, NOW } from "../../world.mjs";

export const tables = [...byOwner, "artifacts", "bots", "routines"];
export const queries = {
  ...byChat,
  ...byComputer,
  nonces: `SELECT to_jsonb(nonce) AS row FROM "pruned_message_nonces" AS nonce WHERE "threadId" LIKE $1`,
};
export const requests = (world) => [...byText(world), left(world, SPACE)];

const SPACE = "clears";
const HI = said("sue", text("Hi"));
const SAM = { as: "sam" };
const HANDED = { native: false };
const HELPER = { trigger: "helper", source: 1, aside: true };
const sent = (name) => ({
  kind: "subagent",
  agentId: "helper",
  name,
  task: "Look around",
  status: "running",
});
const works = (more = {}, chat = {}) => ({
  messages: [HI],
  runs: { run: run("running", more) },
  ...chat,
});
const picture = { mimeType: "image/webp;profile=step-screenshot" };
/** Files of the runs `of`, some of them pictures that replies keep. */
const files = (...of) => ({
  ...Object.fromEntries(
    of.map((name) => [`${name}.webp`, (world, id) => ({ ...picture, runId: id(world, name) })]),
  ),
  "notes.txt": (world, id) => ({ runId: id(world, of[0]) }),
  "loose.webp": () => picture,
});
const STATES = {
  empty: {},
  rests: { messages: [HI, bot(text("Hello")), HI] },
  ...atWork("sue", "sam"),
  ...asking("sue", "sam"),
  "has a helper": {
    messages: [HI, bot(sent("One"), { run: "run" }), bot(sent("Two"))],
    runs: {
      run: run("running", { source: 0 }),
      helper: run("running", { ...HELPER, parent: "run" }),
      second: run("completed", { ...HELPER, source: 2 }),
    },
    kept: files("helper", "run"),
  },
  "kept pictures": {
    messages: [HI, bot(text("Look"), { run: "run" }), bot(text("Again"), { run: "other" })],
    runs: { run: run("completed"), other: run("completed"), quiet: run("completed") },
    kept: files("run", "other", "quiet"),
  },
  "is summed up": {
    messages: [HI, bot(text("Hello"))],
    summed: { historyCompactionSummary: "They greeted", historyCompactedUpToSeq: 0 },
  },
  "is summed up twice": {
    summed: { historyCompactionSummary: "Before", historyCompactionGeneration: 4 },
  },
  "was read": {
    messages: [HI, bot(text("Hello"))],
    reads: [
      ["sue", { unread: true, lastReadSeq: 0 }],
      ["sam", { muted: false, lastReadSeq: 0, unread: true }],
      ["sid", { snoozedUntil: new Date(NOW + DAY) }],
    ],
  },
  "is told more": {
    messages: [HI, said("sue", text("And")), HI],
    runs: { run: run("running") },
    steering: [[1, "run"]],
    events: [
      ["run", "thread.progress", { delta: "Writing" }],
      ["run", "run.started", {}],
    ],
    pruned: "before",
  },
  "has a computer": works(),
  "did something": { ...works(), effects: [["done", "send_email", "completed"]] },
  "has it pinned": { messages: [[...HI.slice(0, 2), { pinnedAt: ago(1), cartedAt: ago(1) }]] },
};
const copies = (states, ways) =>
  Object.fromEntries(
    Object.entries(states).flatMap(([state, chat]) =>
      ways.map((way) => [
        `${state} ${way}`,
        {
          ...chat,
          ...(chat.pruned && { pruned: `${chat.pruned} ${way}` }),
          runs: Object.fromEntries(
            Object.entries(chat.runs ?? {}).map(([name, { clientNonce, ...run }]) => [
              name,
              { ...run, ...(clientNonce && { clientNonce: clientNonce + way }) },
            ]),
          ),
        },
      ]),
    ),
  );

const GROUP = ["ada", "bo", "cy"];
const inGroup = (chat = {}) => ({
  group: GROUP,
  ...chat,
  messages: [HI, bot(text("I am Ada"), { of: "ada" }), ...(chat.messages ?? [])],
});
const GROUPS = {
  "group at rest": inGroup(),
  "group at work": inGroup({
    runs: {
      run: run("running", { of: "ada" }),
      other: run("queued", { of: "bo", person: "sam" }),
    },
  }),
  "group with a helper": inGroup({
    messages: [bot(sent("One"), { of: "ada" })],
    runs: { helper: run("running", { ...HELPER, source: 2, of: "ada" }) },
    kept: files("helper"),
  }),
  "group summed up": inGroup({ summed: { historyCompactionSummary: "They met" } }),
};
const OWN = { owner: { conversationMode: "private" }, member: "sue" };
const CHATS = {
  ...Object.fromEntries(["ada", "bo", "cy"].map((name) => [name, {}])),
  ...copies(STATES, ["shared", "private"]),
  ...copies(GROUPS, ["for all"]),
  "private of sam": works({ person: "sam" }, { ...OWN, member: "sam" }),
  "shared by all": { messages: [HI], owner: { spaceRole: "user" } },
  usable: { messages: [HI], owner: { access: "selected" } },
  editable: { messages: [HI], owner: { access: "selected" } },
  hidden: { messages: [HI], owner: { access: "selected" } },
  archived: { messages: [HI], owner: { archivedAt: ago(1) } },
  "archived group": { ...inGroup(), owner: { archivedAt: ago(1) } },
  side: { side: true, messages: [], runs: { run: run("running") } },
  "side alone": { side: true },
};
for (const name of Object.keys(STATES)) Object.assign(CHATS[`${name} private`], OWN);
const { named, part, seed: add, step } = chats({ space: SPACE, owner: "sue", all: CHATS });

export async function seed(world) {
  for (const person of ["sue", "sam", "sid", "zoe"]) await world.person(person);
  await world.organization("clears-org", { sue: "owner", sam: "member", sid: "member" });
  await world.organization("zoes-org", { zoe: "owner" });
  await world.space(SPACE, "clears-org", ["sue", "sam", "sid"], { isDefault: true });
  await world.space("recalls", "clears-org", ["sue", "sam"]);
  await world.space("zoes", "zoes-org", ["zoe"], { isDefault: true });
  for (const person of ["sue", "sam", "sid"]) await world.session(person, person, "clears-org");
  await world.session("zoe", "zoe", "zoes-org");
  const sealed = await add(world);

  const row = (extra) => ({ spaceId: world.id(SPACE), userId: world.id("sue"), ...extra });
  let place = 0;
  const later = () => {
    place += 1;
    return new Date(NOW - DAY / 2 + place);
  };
  for (const [name, { group, kept = {}, summed, reads = [] }] of Object.entries(CHATS)) {
    const thread = part(world, name, "chat");
    for (const [file, columns] of Object.entries(kept))
      await world.insert("artifacts", {
        ...row({ id: part(world, name, file), name: file, mimeType: "text/plain", size: 5 }),
        ...(group ? { groupId: world.id(named(name)) } : { botId: world.id(named(name)) }),
        hash: "hash",
        storageKey: keep(world, SPACE, `${named(name)}-${file}`),
        createdAt: later(),
        ...columns(world, (_, run) => part(world, name, run)),
      });
    if (summed)
      for (const [column, value] of Object.entries(summed))
        await world.owner.query(`UPDATE "threads" SET "${column}" = $2 WHERE "id" = $1`, [
          thread,
          value,
        ]);
    for (const [person, columns] of reads)
      await world.insert("thread_reads", {
        ...{ threadId: thread, spaceId: world.id(SPACE), userId: world.id(person) },
        ...columns,
      });
    if (!name.startsWith("has a helper") && !name.startsWith("rests")) continue;
    // A helper that never began, and one whose card is in a group.
    for (const helper of ["idle", "elsewhere"])
      await world.insert("threads", {
        ...row({ id: part(world, name, helper), helperBotId: world.id(named(name)) }),
        historyCompactionSummary: "Before",
      });
    await world.run(`${named(name)}-of-group`, named(name), `${named(name)}-elsewhere`, "sue", {
      spaceId: world.id(SPACE),
      status: "running",
      trigger: "helper",
      sourceMessageId: part(world, "group at rest for all", 1),
      createdAt: later(),
    });
  }
  for (const way of ["shared", "private"]) {
    const name = named(`has a computer ${way}`);
    await computer(world, SPACE, "sue", name, { providerRef: "ref", state: "running" });
    await lease(world, name, name, `${name}-run`);
    // What a helper said, and what its chat was summed up to.
    const helper = named(`has a helper ${way}`);
    const chat = world.id(`${helper}-helper-chat`);
    await world.insert("messages", {
      ...{ id: `${chat}-0`, threadId: chat, seq: 0, role: "bot", botId: world.id(helper) },
      ...{ blocks: JSON.stringify([text("Found")]), createdAt: later() },
      runId: world.id(`${helper}-helper`),
    });
    await world.owner.query(
      `UPDATE "threads" SET "nextMessageSeq" = 1, "historyCompactionSummary" = 'So far' WHERE "id" = $1`,
      [chat],
    );
  }
  // Work beside a message.
  const beside = `${named("side")}-beside`;
  await world.run(`${beside}-run`, named("side"), beside, "sue", {
    ...{ spaceId: world.id(SPACE), status: "running", createdAt: later() },
  });
  await world.insert("messages", {
    ...{ id: world.id(`${beside}-0`), threadId: world.id(beside), seq: 0, role: "user" },
    ...{ blocks: JSON.stringify([text("Aside")]), createdAt: later() },
  });
  for (const [bot, role] of [
    ["usable", "user"],
    ["editable", "editor"],
  ])
    await world.insert("bot_members", {
      ...{ spaceId: world.id(SPACE), userId: world.id("sam"), role },
      botId: world.id(named(bot)),
    });

  // A Space with a service that remembers.
  await remembers(world, "recalls", "sue");
  for (const [bot, columns] of [
    ["recalling", {}],
    ["recalling-own", { conversationMode: "private" }],
  ]) {
    await world.bot(bot, "sue", "recalls", columns);
    const of = { ...row({ id: world.id(`${bot}-chat`) }), spaceId: world.id("recalls") };
    await world.insert("threads", {
      ...of,
      ...(columns.conversationMode
        ? { memberBotId: world.id(bot), memberUserId: world.id("sue") }
        : { botId: world.id(bot) }),
    });
    await world.insert("messages", {
      ...{ id: world.id(`${bot}-0`), threadId: of.id, seq: 0, role: "user", createdAt: ago(1) },
      blocks: JSON.stringify([text("Hi")]),
    });
  }
  world.seal(sealed);
}

const nothing = () => ({});
const clear = (name, extra) => step("threads/clear", name, nothing, extra);
const recalling = (bot, extra = {}) => ({
  call: "threads/clear",
  name: `threads/clear ${bot}`,
  as: "sue",
  headers: (world) => ({ "x-rakazo-space-id": world.id("recalls") }),
  input: (world) => ({ botId: world.id(bot) }),
  ...extra,
});

export const steps = [
  ...Object.keys(STATES).flatMap((state) => [
    clear(`${state} shared`),
    clear(`${state} private`, SAM),
    clear(`${state} private`),
  ]),
  ...Object.keys(GROUPS).map((state) => clear(`${state} for all`, SAM)),
  // Once more has nothing left.
  clear("rests shared"),
  clear("group at work for all"),
  clear("private of sam"),
  clear("private of sam", SAM),
  ...["shared by all", "usable", "editable", "hidden"].flatMap((name) => [
    clear(name, SAM),
    clear(name, { as: "sid" }),
  ]),
  clear("archived"),
  clear("archived group"),
  step("threads/clear", "side", (world) => ({ sideThreadId: part(world, "side", "beside") })),
  clear("side", SAM),
  clear("side alone"),
  clear("empty shared", { as: "zoe" }),
  { call: "threads/clear", name: "threads/clear nothing", as: "sue", input: nothing },
  recalling("recalling", HANDED),
  recalling("recalling-own"),
];
