// Groups that members rename, fill anew, put away, bring back and delete.
import { text } from "../../blocks.mjs";
import {
  bot,
  queries as byChat,
  tables as byOwner,
  requests as byText,
  chats,
  run,
  said,
} from "../../chats.mjs";
import { queries as byComputer, computer } from "../../computers.mjs";
import { remembers } from "../../memory-services.mjs";
import { keep, left } from "../../stored-files.mjs";
import { ago, DAY, NOW } from "../../world.mjs";

export const tables = [
  ...byOwner,
  ...["bots", "routines", "artifacts", "pages", "page_images", "secrets", "audit_events"],
];
export const queries = {
  ...byChat,
  ...byComputer,
  members: `SELECT to_jsonb(member) - 'id' - 'createdAt' || jsonb_build_object('at', row_number() OVER (
      PARTITION BY member."groupId" ORDER BY member."createdAt", member."botId")) AS row
    FROM "chat_group_members" AS member WHERE member."groupId" LIKE $1`,
  jobs: `SELECT jsonb_build_object('key', job.key, 'task', task.identifier, 'payload', (job.payload::jsonb
      - '__rakazoLog'), 'at', job.run_at) AS row FROM graphile_worker._private_jobs AS job
    JOIN graphile_worker._private_tasks AS task ON task.id = job.task_id WHERE job.key LIKE 'routine:' || $1`,
};
export const requests = (world) => [...byText(world), left(world, SPACE)];

const SPACE = "herd";
const HI = said("sue", text("Hi"));
const SAM = { as: "sam" };
const HANDED = { native: false };
const GROUP = ["ada", "bo", "cy"];
const HELPER = { trigger: "helper", source: 1, aside: true };
const card = { kind: "subagent", agentId: "a", name: "S", task: "Look", status: "running" };
const holding = (members, runs = {}, chat = {}) => ({
  group: members,
  messages: [HI, bot(card, { of: members[0] })],
  runs,
  ...chat,
});
const busy = {
  run: run("running", { of: "ada" }),
  other: run("queued", { of: "bo", person: "sam" }),
  asking: run("waiting_input", { of: "cy", trigger: "created" }),
  helper: run("running", { ...HELPER, of: "ada" }),
  over: run("completed", { of: "ada" }),
};
const progress = [
  ["run", "thread.progress", { delta: "Writing" }],
  ["run", "thread.meta", { activity: { thinking: true } }],
  ["over", "thread.progress", { delta: "Done" }],
];
const AWAY = { archivedAt: ago(1) };
const on = (name) => ({ computerId: (world) => world.id(`computer-${name}`) });
const BOTS = {
  ...{ ada: {}, bo: {}, cy: {}, dee: {}, eli: {} },
  fox: AWAY,
  gil: { ...AWAY, ...on("gil") },
  hal: { ...AWAY, ...on("hal") },
  own: { conversationMode: "private" },
  chosen: { access: "selected" },
  bare: AWAY,
};
const LISTS = {
  rename: holding(GROUP),
  "rename to nothing": holding(GROUP),
  "pin and file": holding(GROUP, {}, { owner: { pinned: true } }),
  "take out": holding(GROUP, { ...busy }),
  "take out one at rest": holding(GROUP, { run: run("running", { of: "bo" }) }),
  "take out one at a computer": holding(GROUP, { run: run("running", { of: "ada" }) }),
  "put in": holding(["ada", "bo"], { run: run("running", { of: "ada" }) }),
  reorder: holding(GROUP),
  "one away": holding(["ada", "fox", "bo"]),
  "two away": holding(["ada", "fox", "gil"]),
  "all away": holding(["fox", "gil"]),
  "put away": holding(GROUP, {}, { owner: AWAY }),
  "archive at rest": holding(GROUP, {}, { owner: { pinned: true } }),
  "archive at work": holding(GROUP, busy, { events: progress }),
  "archive at a computer": holding(GROUP, { run: run("running", { of: "ada" }) }),
  "archive at a computer that is off": holding(GROUP, { run: run("running", { of: "bo" }) }),
  "archive half done": holding(GROUP, { run: run("cancelled", { of: "bo" }) }, { owner: AWAY }),
  "archive half done at a computer": holding(
    GROUP,
    { run: run("cancelled", { of: "ada" }) },
    { owner: AWAY },
  ),
  "restore plain": holding(GROUP, {}, { owner: AWAY }),
  "restore open": holding(GROUP),
  "restore with bots": holding(["dee", "gil", "bare"], {}, { owner: AWAY }),
  "restore too many": holding(["dee", "hal"], {}, { owner: AWAY }),
  "remove at rest": holding(GROUP),
  "remove at work": holding(GROUP, busy, { events: progress }),
  "remove at a computer": holding(GROUP, { run: run("running", { of: "ada" }) }),
  "remove put away": holding(GROUP, {}, { owner: AWAY }),
  "remove with files": holding(GROUP, { run: run("completed", { of: "ada" }) }),
  "remove without members": holding(GROUP),
  "remove without a chat": holding(GROUP),
};
const {
  named,
  seed: add,
  step,
} = chats({
  space: SPACE,
  owner: "sue",
  all: { ...Object.fromEntries(Object.keys(BOTS).map((name) => [name, {}])), ...LISTS },
});

export async function seed(world) {
  for (const person of ["sue", "sam", "sid", "zoe"]) await world.person(person);
  await world.organization("herd-org", { sue: "owner", sam: "member", sid: "member" });
  await world.organization("zoes-org", { zoe: "owner" });
  await world.space(SPACE, "herd-org", ["sue", "sam", "sid"], { isDefault: true });
  await world.space("recalls", "herd-org", ["sue", "sam"]);
  await world.space("zoes", "zoes-org", ["zoe"], { isDefault: true });
  for (const person of ["sue", "sam", "sid"]) await world.session(person, person, "herd-org");
  await world.session("zoe", "zoe", "zoes-org");
  await world.bot("zoes-bot", "zoe", "zoes");
  await computer(world, SPACE, "sue", "gil");
  // One more than the person may have in use.
  await computer(world, SPACE, "sam", "hal");
  for (const at of [0, 1, 2, 3, 4]) {
    await computer(world, SPACE, "sam", `used-${at}`);
    await world.bot(`used-${at}`, "sam", SPACE, { computerId: world.id(`computer-used-${at}`) });
  }
  const sealed = await add(world);
  for (const [name, columns] of Object.entries(BOTS))
    for (const [column, value] of Object.entries(columns))
      await world.owner.query(`UPDATE "bots" SET "${column}" = $2 WHERE "id" = $1`, [
        world.id(named(name)),
        typeof value === "function" ? value(world) : value,
      ]);

  for (const [name, person, extra] of [
    ["first", "sue", {}],
    ["second", "sam", {}],
    ["theirs", "zoe", { spaceId: world.id("zoes") }],
  ])
    await world.insert("bot_sections", {
      ...{ id: world.id(`section-${name}`), spaceId: world.id(SPACE), userId: world.id(person) },
      ...{ name, updatedAt: ago(1), ...extra },
    });
  await world.owner.query(`UPDATE "chat_groups" SET "sectionId" = $2 WHERE "id" = $1`, [
    world.id(named("pin and file")),
    world.id("section-first"),
  ]);

  await computer(world, SPACE, "sue", "on", { providerRef: "ref", state: "running" });
  await computer(world, SPACE, "sue", "off");
  const holds = async (name, computer, bot, extra) => {
    const run = `${named(name)}-run`;
    await world.insert("computer_execution_leases", {
      ...{ id: world.id(`lease-${named(name)}`), computerId: world.id(`computer-${computer}`) },
      ...{ botId: world.id(bot), runId: world.id(run), fence: 1, updatedAt: ago(1) },
      ...{ expiresAt: new Date(NOW + 600_000), ...extra },
    });
  };
  for (const [index, [name, of]] of [
    ["take out one at a computer", "on"],
    ["archive at a computer", "on"],
    ["archive at a computer that is off", "off"],
    ["archive half done", "off"],
    ["archive half done at a computer", "on"],
    ["remove at a computer", "on"],
  ].entries())
    await holds(name, of, `worker-${index}`);

  // Routines that went off with their bots.
  const routine = (name, bot, columns = {}) =>
    world.insert("routines", {
      ...{ id: world.id(`herd-${name}`), spaceId: world.id(SPACE), userId: world.id("sue") },
      ...{ botId: world.id(named(bot)), name, prompt: "Work", crons: ["0 9 1 1 *"] },
      ...{ active: false, resumeOnRestore: true, updatedAt: ago(1) },
      ...columns,
    });
  await routine("yearly", "gil");
  await routine("several", "gil", { crons: ["0 9 1 1 *", "@once 2020-01-01T00:00", "0 8 1 1 *"] });
  await routine("zoned", "bare", { timezone: "Asia/Jakarta" });
  await routine("of-sam", "gil", { userId: world.id("sam") });
  await routine("off", "gil", { resumeOnRestore: false });
  await routine("of-one-too-many", "hal");
  await routine("of-an-open-one", "dee");
  await world.insert("bot_template_shares", {
    ...{ id: world.id("share"), templateId: world.id("share"), botId: world.id(named("gil")) },
    ...{ userId: world.id("sue"), version: 1, template: "{}", updatedAt: ago(1) },
  });

  // What goes with a group that is deleted.
  const group = world.id(named("remove with files"));
  const files = [
    ["notes.txt", {}],
    ["mine.txt", { memberUserId: world.id("sam") }],
    ["elsewhere.txt", { groupId: null, botId: world.id(named("ada")) }],
  ];
  const of = { spaceId: world.id(SPACE), userId: world.id("sue") };
  for (const [name, columns] of files)
    await world.insert("artifacts", {
      ...{ id: world.id(`herd-${name}`), ...of, groupId: group, name, mimeType: "text/plain" },
      ...{ size: 5, hash: "hash", storageKey: keep(world, SPACE, name), createdAt: ago(1) },
      ...columns,
    });
  for (const [name, columns] of [
    ["shared", { groupId: group, visibility: "public" }],
    ["plain", { groupId: group }],
    ["kept", { botId: world.id(named("ada")), visibility: "public" }],
  ]) {
    const secret = world.id(`herd-link-${name}`);
    if (columns.visibility)
      await world.insert("secrets", { id: secret, ...of, kind: "page-share", ciphertext: "x" });
    await world.insert("pages", {
      ...{ id: world.id(`herd-page-${name}`), ...of, title: name, createdAt: ago(1) },
      ...(columns.visibility && { shareSecretId: secret, shareTokenHash: world.id(name) }),
      ...{ updatedAt: ago(1), ...columns },
    });
    await world.insert("page_images", {
      ...{ id: world.id(`herd-image-${name}`), pageId: world.id(`herd-page-${name}`) },
      ...{ spaceId: world.id(SPACE), hash: "hash", mimeType: "image/png", width: 1, height: 1 },
      ...{ size: 5, storageKey: keep(world, SPACE, `image-${name}`), createdAt: ago(1) },
    });
  }
  await world.owner.query(`DELETE FROM "chat_group_members" WHERE "groupId" = $1`, [
    world.id(named("remove without members")),
  ]);
  await world.owner.query(`DELETE FROM "threads" WHERE "groupId" = $1`, [
    world.id(named("remove without a chat")),
  ]);

  await remembers(world, "recalls", "sue");
  for (const bot of ["one", "two"]) await world.bot(`recalls-${bot}`, "sue", "recalls");
  const recalls = { spaceId: world.id("recalls"), userId: world.id("sue") };
  await world.insert("chat_groups", {
    ...{ id: world.id("recalling"), ...recalls, name: "Recalling", updatedAt: ago(1) },
  });
  await world.insert("threads", {
    ...{ id: world.id("recalling-chat"), ...recalls, groupId: world.id("recalling") },
  });
  for (const [at, bot] of ["one", "two"].entries())
    await world.insert("chat_group_members", {
      ...{ id: world.id(`recalling-${bot}`), groupId: world.id("recalling") },
      ...{ botId: world.id(`recalls-${bot}`), createdAt: new Date(NOW - DAY + at) },
    });
  world.seal(sealed);
}

let count = 0;
const change = (name, given, extra = {}) => {
  count += 1;
  const { botIds, expectedBotIds, sectionId, ...rest } = given;
  const ids = (world, names) =>
    names.map((bot) => world.id(bot.includes("zoes") ? bot : named(bot)));
  const input = (world) => ({
    ...rest,
    ...(botIds && { botIds: ids(world, botIds) }),
    ...(expectedBotIds && { expectedBotIds: ids(world, expectedBotIds) }),
    ...(sectionId !== undefined && { sectionId: sectionId && world.id(sectionId) }),
  });
  return step("groups/update", name, input, { ...extra, name: `${count}` });
};
const act = (call, name, extra) => step(`groups/${call}`, name, () => ({}), extra);

export const steps = [
  change("rename", { name: "  The new name \n" }),
  change("rename", { name: "Named by \u202e sam" }, SAM),
  change("rename", { name: "x".repeat(200) }),
  change("rename", { name: "x".repeat(20_000) }),
  change("rename", {}),
  change("rename", { name: "x" }, { as: "zoe" }),
  change("missing", { name: "x" }),
  change("rename to nothing", { name: "   " }),
  change("rename to nothing", { name: "\u200b" }),
  change("rename to nothing", { name: "" }),
  change("pin and file", { pinned: false }),
  change("pin and file", { pinned: true, sectionId: "section-second" }),
  change("pin and file", { sectionId: null }),
  change("pin and file", { sectionId: "section-theirs" }),
  change("pin and file", { sectionId: "nothing" }),
  change("pin and file", { sectionId: "" }),
  change("take out", { botIds: ["cy", "dee"] }),
  change("take out", { botIds: ["ada", "dee"], expectedBotIds: ["ada", "bo", "cy"] }),
  change("take out one at rest", { botIds: ["ada", "bo"], name: "Two" }, SAM),
  change("take out one at a computer", { botIds: ["bo", "cy"] }, HANDED),
  change("put in", { botIds: ["ada", "bo", "cy"], expectedBotIds: ["bo", "ada"] }),
  change("put in", { expectedBotIds: ["ada", "bo", "cy", "dee"] }),
  change("put in", { expectedBotIds: ["ada", "bo", "dee"] }),
  change("put in", { expectedBotIds: ["ada", "bo", "cy"], pinned: true }),
  change("reorder", { botIds: ["cy", "ada", "bo"] }),
  change("reorder", { botIds: ["cy"] }),
  change("reorder", { botIds: ["cy", "cy"] }),
  change("reorder", { botIds: ["cy", "fox"] }),
  change("reorder", { botIds: ["cy", "own"] }),
  change("reorder", { botIds: ["cy", "chosen"] }, SAM),
  change("reorder", { botIds: ["cy", "chosen"] }),
  change("reorder", { botIds: ["cy", "zoes-bot"] }),
  change("reorder", { botIds: ["cy", "nobody"] }),
  change("one away", { name: "Still two", expectedBotIds: ["ada", "bo"] }),
  change("one away", { name: "x", expectedBotIds: ["ada", "bo", "fox"] }),
  change("one away", { botIds: ["ada", "bo"] }),
  change("two away", { name: "x" }),
  change("two away", { name: "Again two", botIds: ["ada", "dee"] }),
  change("all away", { name: "x" }),
  change("put away", { name: "x" }),
  change("put away", { name: "x", botIds: ["ada", "bo"] }),

  act("archive", "archive at rest", SAM),
  act("archive", "archive at rest"),
  act("archive", "archive at work"),
  act("archive", "archive at work"),
  act("archive", "archive at a computer", HANDED),
  act("archive", "archive at a computer that is off"),
  act("archive", "archive half done"),
  act("archive", "archive half done"),
  act("archive", "archive half done at a computer", HANDED),
  act("archive", "rename", { as: "zoe" }),
  act("archive", "missing"),

  act("restore", "restore plain", SAM),
  act("restore", "restore open"),
  act("restore", "restore with bots"),
  act("restore", "restore with bots"),
  act("restore", "restore too many"),
  act("restore", "archive at rest"),
  act("restore", "rename", { as: "zoe" }),
  act("restore", "missing"),

  act("remove", "remove at rest", { as: "zoe" }),
  act("remove", "remove at rest", SAM),
  act("remove", "remove at rest"),
  act("remove", "remove at work"),
  act("remove", "remove at a computer", HANDED),
  act("remove", "remove put away"),
  act("remove", "remove with files"),
  act("remove", "remove without members"),
  act("remove", "remove without a chat"),
  act("remove", "missing"),
  {
    ...{ call: "groups/remove", name: "groups/remove that recalls", as: "sue", ...HANDED },
    headers: (world) => ({ "x-rakazo-space-id": world.id("recalls") }),
    input: (world) => ({ groupId: world.id("recalling") }),
  },
  ...["archive", "restore", "remove", "update"].map((name) => ({
    ...{ call: `groups/${name}`, name: `groups/${name} nobody's`, as: "sue" },
    input: () => ({ groupId: "nobodys" }),
  })),
  ...["list", "listArchived"].map((name) => ({
    ...{ call: `groups/${name}`, name: `groups/${name} after all`, as: "sue" },
    input: () => undefined,
  })),
];
