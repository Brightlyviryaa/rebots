import { createHash } from "node:crypto";
// `PARITY_ENV='{"INBOUND_EMAIL_DOMAIN":"bots.example.com","INBOUND_EMAIL_SECRET":"parity-inbound-secret-0123456789abcdef"}'`
// lets the server receive email.
import { ago } from "../../world.mjs";
import { cli, connect, key } from "../models/models.mjs";

const json = (value) => JSON.stringify(value);
const LATER = "2099-03-01T09:00:00.000Z";
const at = (days) => new Date(Date.UTC(2099, 1, 1 + days, 9));
const WATCH = { kind: "command", command: "ls", everyMinutes: 15, loud: false };
const TRACKED = { ...WATCH, track: ["id"] };
const STATE = { checkedAt: "now", outcome: "baseline", fingerprint: null, detail: null };
const words = (...contains) => ({ contains });
const NAMES = ["shared", "own", "member", "select", "noisy", "quiet", "guarded", "old", "group"];

export async function seed(world) {
  const bot = (name, person, extra = {}) => world.bot(`routines-${name}`, person, "home", extra);
  const thread = (name, extra = {}) => world.thread(`chat-${name}`, `routines-${name}`, extra);
  const PRIVATE = { conversationMode: "private" };
  await bot("shared", "ann", { webhookSecretId: "secret" });
  await bot("own", "ann", PRIVATE);
  await bot("member", "bob", { ...PRIVATE, spaceRole: "editor" });
  await bot("select", "bob", { access: "selected" });
  await bot("noisy", "bob", { spaceRole: "editor" });
  await bot("quiet", "ann");
  await bot("guarded", "ann", { disabledBuiltinTools: ["user_computer_shell"] });
  await bot("old", "ann", { archivedAt: ago(1) });
  await bot("group", "ann");
  for (const name of ["shared", "select", "noisy", "guarded", "old", "group"]) await thread(name);
  for (const [name, person] of [
    ["own", "ann"],
    ["own", "bob"],
    ["member", "bob"],
  ])
    await world.insert("threads", {
      id: world.id(`chat-${name}-${person}`),
      spaceId: world.id("home"),
      memberBotId: world.id(`routines-${name}`),
      memberUserId: world.id(person),
      userId: world.id(person),
    });
  await world.insert("chat_groups", {
    id: world.id("routines-group-chat"),
    spaceId: world.id("home"),
    userId: world.id("ann"),
    name: "Group",
    updatedAt: ago(1),
  });
  await world.insert("threads", {
    id: world.id("chat-of-group"),
    spaceId: world.id("home"),
    groupId: world.id("routines-group-chat"),
    userId: world.id("ann"),
  });
  await world.insert("bot_email_addresses", {
    name: world.id("mail").toLowerCase(),
    botId: world.id("routines-shared"),
  });
  await world.insert("user_devices", {
    id: world.id("computer"),
    userId: world.id("ann"),
    name: "Computer",
    platform: "darwin",
    tokenHash: world.id("token"),
  });
  await connect(world, "ann", ["openai", key()], 1);
  await connect(world, "ann", ["claude-code", cli({ enabledModelIds: ["a"] })], 2);

  let made = 0;
  const routine = (name, of = "shared", extra = {}, person = "ann") =>
    world.insert("routines", {
      id: world.id(`routine-${name}`),
      spaceId: world.id("home"),
      botId: world.id(`routines-${of}`),
      userId: world.id(person),
      name: `Routine ${name}`,
      prompt: "Say hello",
      crons: ["0 9 * * *"],
      createdAt: ago(100 - ++made),
      updatedAt: ago(1),
      ...extra,
    });
  const filters = (value) => ({ eventFilters: json(value) });
  await routine("plain");
  await routine("late", "shared", { active: true, nextRunAt: ago(1), lastRunAt: ago(2) });
  await routine("soon", "shared", { active: true, nextRunAt: at(3), endsAt: at(20) });
  await routine("events", "shared", {
    crons: [],
    active: true,
    webhookEnabled: true,
    githubEnabled: true,
    messageProvider: "slack",
    emailSenders: "owner",
    ...filters({ webhook: words("a"), chat: { where: { from: ["bob"] } }, email: words("b", "c") }),
    subscriptions: json([{ kind: "event", topic: "deals", contains: ["x"] }, { kind: "webhook" }]),
  });
  await routine("unread", "shared", {
    emailSenders: "everyone",
    subscriptions: json([{ kind: "event" }]),
    watchState: json({ outcome: "none" }),
    eventFilters: json({ webhook: {} }),
  });
  await routine("model", "shared", {
    modelProvider: "azure-openai-responses",
    modelId: "gpt-6-luna",
    thinkingLevel: "high",
  });
  await routine("openai", "shared", {
    modelProvider: "openai",
    modelId: "gpt-6-luna",
    thinkingLevel: "low",
  });
  const watch = (value) => ({ crons: [], watch: json(value), active: true });
  await routine("watch", "shared", { ...watch(WATCH), nextRunAt: at(1), watchState: json(STATE) });
  await routine("tracked", "shared", {
    ...watch({ ...TRACKED, routeKey: "computer", installId: "i" }),
    ...filters({ watch: words("up") }),
    watchState: json(STATE),
  });
  await routine("moved", "shared", {
    ...watch({ kind: "tool", tool: "look", everyMinutes: 15, routeKey: "transferred" }),
    active: false,
  });
  await routine("unreadable watch", "shared", watch({ kind: "later" }));
  await routine("once", "shared", { crons: ["@once"] });
  await routine("once waiting", "shared", { crons: ["@once"], active: true, nextRunAt: at(1) });
  await routine("once over", "shared", { crons: ["@once"], lastRunAt: ago(1) });
  await routine("ending", "shared", { active: true, endsAt: at(5), lastRunAt: ago(1) });
  await routine("approved", "shared", {
    prompt: "Clean up",
    computerPromptHash: createHash("sha256").update("Clean up").digest("hex"),
  });
  await routine("in group", "group", { threadId: world.id("chat-of-group") });
  await routine("of bob", "shared", { active: true, nextRunAt: at(2) }, "bob");
  await routine("of bob in private", "own", { memberUserId: world.id("bob") }, "bob");
  await routine("of ann in private", "own", { memberUserId: world.id("ann") });
  await routine("before private", "own");
  await routine("group before private", "own", { threadId: world.id("chat-of-group") }, "bob");
  await routine("shared but private", "shared", { memberUserId: world.id("ann") });
  await routine("of gone", "shared", { memberUserId: world.id("gone") }, "gone");
  await routine("by gone", "shared", {}, "gone");
  await routine("guarded", "guarded");
  await routine("quiet", "quiet");
  await routine("of member", "member", {}, "bob");
  await routine("select", "select", {}, "bob");
  await routine("by ann", "select");
  await routine("noisy", "noisy");
  await routine("old", "old", { active: true });
  await routine("history");
  for (const name of ["remove one", "remove two", "remove three", "remove four"])
    await routine(name, name === "remove four" ? "old" : "shared", { active: true });

  const run = (name, days, extra = {}, chat = "shared") =>
    world.run(`routine-run-${name}`, "routines-shared", `chat-${chat}`, "ann", {
      trigger: "routine",
      routineId: world.id("routine-history"),
      createdAt: ago(days),
      ...extra,
    });
  await run("first", 30, { startedAt: ago(29.5), completedAt: ago(29), lateSince: ago(31) });
  await run("failed", 29, { status: "failed", error: "429 rate limited" });
  await run("lost", 28, { status: "failed", error: "Stopped because the bot restarted" });
  await run("completed with error", 27, { error: "500 none" });
  await run("same a", 26);
  await run("same b", 26);
  await run("same c", 26);
  await run("elsewhere", 25, {}, "own-bob");
  await run("mine", 24, {}, "own-ann");
  await run("group", 23, {}, "of-group");
  await run("queued", 22, { status: "queued" });
  await run("running", 21, { status: "running" });
  for (let index = 0; index < 22; index += 1) await run(`many ${index}`, 20 - index / 2);
  await run("other", 2, { status: "running", routineId: world.id("routine-plain") });
  let seq = 0;
  const message = (name, of, role, chat = "shared") =>
    world.insert("messages", {
      id: world.id(`routine-message-${name}`),
      threadId: world.id(`chat-${chat}`),
      seq: 100 + seq++,
      role,
      blocks: json([{ kind: "text", text: "Hello" }]),
      runId: world.id(`routine-run-${of}`),
    });
  await message("asked", "first", "user");
  await message("one", "first", "bot");
  await message("two", "first", "bot");
  await message("astray", "failed", "bot", "own-ann");
  await message("three", "group", "bot", "of-group");
  await world.owner.query(`UPDATE "threads" SET "nextMessageSeq" = 200 WHERE "id" LIKE $1`, [
    `${world.id("chat-")}%`,
  ]);
}

const call = (path, name, input, extra = {}) => ({
  call: `routines/${path}`,
  name: `${path} ${name}`,
  as: "ann",
  input,
  unordered: path.startsWith("list"),
  ...extra,
});
const list = (bot, extra, step) =>
  call(
    "list",
    `${bot} ${step?.as ?? ""}`,
    (world) => ({ botId: world.id(`routines-${bot}`), ...extra }),
    step,
  );
const history = (name, input, step) =>
  call("history", name, (world) => ({ routineId: world.id("routine-history"), ...input }), step);
const page = (name, limit, step) =>
  history(
    name,
    { limit },
    {
      save: (world, answer) => {
        world.saved.before = answer.nextCursor;
      },
      ...step,
    },
  );
const BASE = {
  name: "New",
  prompt: "Do it",
  crons: ["0 9 * * *"],
  timezone: "Asia/Jakarta",
  active: true,
  notify: true,
};
let named = 0;
const create = (name, input = {}, bot = "shared", step = {}) =>
  call("create", name, (world) => ({ ...BASE, botId: world.id(`routines-${bot}`), ...input }), {
    unorderedLog: true,
    ...step,
  });
const update = (routine, name, input, step = {}) =>
  call(
    "update",
    `${routine}: ${name} ${++named}`,
    (world) => ({ routineId: world.id(`routine-${routine}`), ...input }),
    { unorderedLog: true, ...step },
  );
const remove = (routine, step) =>
  call(
    "remove",
    `${routine} ${step?.as ?? ""}`,
    (world) => ({
      routineId: world.id(`routine-${routine}`),
    }),
    step,
  );
const PASSED = { native: false };
const PAGE = { kind: "http", url: "https://example.com/" };
const BOB = { as: "bob" };
const chat = (name) => ({
  call: "threads/messages",
  name: `what ${name} says`,
  as: name === "member" ? "bob" : "ann",
  crossed: true,
  input: (world) => ({ botId: world.id(`routines-${name}`) }),
});
const EVENT = { kind: "event", topic: "deals" };

export const steps = [
  ...NAMES.map((name) => list(name)),
  ...NAMES.map((name) => list(name, {}, BOB)),
  list("shared", { includeActiveRuns: true }),
  list("shared", { includeActiveRuns: true }, BOB),
  list("shared", { includeActiveRuns: false }, { as: "cat" }),
  list("none"),
  ...["ann", "bob"].map((as) =>
    call(
      "listForMentions",
      as,
      (world) => ({
        botIds: [...NAMES, "none", "shared"].map((name) => world.id(`routines-${name}`)),
      }),
      { as },
    ),
  ),
  call("listForMentions", "nothing", { botIds: [] }),

  history("whole"),
  history("whole for bob", {}, BOB),
  history("elsewhere", {}, { as: "cat" }),
  page("first page", 5),
  ...["second", "third"].map((name) =>
    call(
      "history",
      `${name} page`,
      (world) => ({
        routineId: world.id("routine-history"),
        limit: 5,
        before: world.saved.before,
      }),
      {
        save: (world, answer) => {
          world.saved.before = answer.nextCursor;
        },
      },
    ),
  ),
  history("at none", { before: { id: "zzz", createdAt: ago(26).toISOString() }, limit: 2 }),
  history("with an offset", { before: { id: "zzz", createdAt: "2020-01-01T00:00:00+07:00" } }),
  ...["plain", "of gone", "old", "select", "of member", "none"].map((name) =>
    call("history", name, (world) => ({ routineId: world.id(`routine-${name}`) })),
  ),
  history("too many", { limit: 21 }),

  create("plain"),
  create("off", { active: false, notify: false }),
  create("two schedules", { crons: ["0 9 * * *", "30 8 * * 1"] }),
  create("once off", { crons: ["@once"], active: false }),
  create("once", { crons: ["@once"] }),
  create("mixed", { crons: ["@once", "0 9 * * *"] }),
  create("mixed off", { crons: ["@once", "0 9 * * *"], active: false }),
  create("broken schedule", { crons: ["0 9 * *"] }),
  create("broken schedule off", { crons: ["0 9 * * *", "61 * * * *"], active: false }),
  create("never", { crons: ["0 0 31 2 *"] }),
  create("unknown zone", { timezone: "Mars/Base" }),
  create("everything", {
    name: "A\u202eB\u0000 name",
    prompt: "Hello \u0000 there \u202e",
    inChat: true,
    sendToMessagingApp: false,
    rememberItems: true,
    endsAt: LATER,
  }),
  create("webhook", { crons: [], webhookEnabled: true }),
  create("webhook off", { crons: [], webhookEnabled: true, active: false }),
  create("webhook elsewhere", { crons: [], webhookEnabled: true }, "noisy"),
  create("chat elsewhere", { crons: [], messageProvider: "slack" }, "noisy"),
  create("event elsewhere", { crons: [], subscriptions: [EVENT] }, "noisy"),
  create("git", {
    crons: [],
    githubEnabled: true,
    messageProvider: "Slack",
    eventFilters: { git: { where: { branch: ["main"] } }, chat: words("a", "b") },
  }),
  create("email", { crons: [], emailSenders: "owner" }),
  create("email without an address", { crons: [], emailSenders: "domain" }, "quiet"),
  create("subscriptions", {
    crons: [],
    webhookEnabled: true,
    subscriptions: [
      { kind: "git", where: { branch: ["main"] } },
      { kind: "chat", provider: "slack", contains: ["a"], where: { from: ["bob"] } },
      { ...EVENT, contains: ["b"] },
    ],
  }),
  create("subscriptions, none", { subscriptions: [] }),
  create("nothing", { crons: [] }),
  create("filter without a trigger", { eventFilters: { webhook: words("a") } }),
  create("past end", { endsAt: "2020-01-01T00:00:00Z" }),
  create("end before the next run", { crons: ["0 0 29 2 *"], endsAt: "2027-01-02T00:00:00Z" }),
  create("end of a webhook", { webhookEnabled: true, endsAt: LATER }),
  create("end of only a webhook", { crons: [], webhookEnabled: true, endsAt: LATER }),
  create("end of a one-shot", { crons: ["@once"], active: false, endsAt: LATER }),
  create("model", { modelProvider: "openai", modelId: "gpt-6-luna", thinkingLevel: "high" }),
  create("unknown model", { modelProvider: "openai", modelId: "gpt-none" }),
  create("unconnected model", { modelProvider: "anthropic", modelId: "claude-opus-5" }),
  create("cli model", { modelProvider: "claude-code", modelId: "a" }),
  create("half a model", { modelProvider: "openai" }),
  create("level alone", { thinkingLevel: "low" }),
  create("in a private bot", {}, "own"),
  create("in a private bot by bob", {}, "own", BOB),
  create("in another's private bot", {}, "member"),
  create("without a chat", {}, "quiet"),
  create("viewer only", {}, "shared", BOB),
  create("in one not theirs", {}, "select"),
  create("archived", {}, "old"),
  create("a tool", { crons: [], watch: { kind: "tool", tool: "nothing" } }, "shared", PASSED),
  create("a page", { crons: [], watch: PAGE }, "shared", PASSED),
  create("a schedule and a watch", { watch: PAGE }, "shared", PASSED),
  create("a listed watch", { crons: [], watch: [] }, "shared", PASSED),
  call("create", "not JSON", undefined, {
    body: "{",
    headers: { "content-type": "application/json" },
  }),
  list("own"),
  list("own", {}, BOB),

  update("plain", "nothing", {}),
  update("plain", "same", { name: "Routine plain", notify: true }),
  update("plain", "texts", { name: "New\u202e name", prompt: "Other \u202e\u0000 prompt" }),
  update("plain", "on", { active: true }),
  update("plain", "on again", { active: true }),
  update("plain", "crons", { crons: ["15 10 * * 1", "0 0 1 * *"] }),
  update("plain", "same crons", { crons: ["15 10 * * 1", "0 0 1 * *"] }),
  update("plain", "zone", { timezone: "America/New_York" }),
  update("plain", "flags", {
    notify: false,
    inChat: true,
    sendToMessagingApp: false,
    rememberItems: true,
  }),
  update("plain", "end", { endsAt: LATER }),
  update("plain", "zone with its end", { timezone: "Asia/Tokyo" }),
  update("plain", "past end", { endsAt: "2020-01-01T00:00:00Z" }),
  update("plain", "early end", { crons: ["0 0 29 2 *"], endsAt: "2027-01-02T00:00:00Z" }),
  update("plain", "a webhook beside an end", { webhookEnabled: true }),
  update("plain", "no end", { endsAt: null }),
  update("plain", "off", { active: false }),
  update("plain", "broken cron", { crons: ["x"] }),
  update("plain", "mixed", { crons: ["@once", "* * * * *"] }),
  update("plain", "made a one-shot", { crons: ["@once"], active: true }),
  update("plain", "made a one-shot off", { crons: ["@once"] }),
  update("plain", "no trigger", { crons: [] }),
  update("plain", "run time", { crons: ["0 1 * * *"], runAt: LATER }),
  update("plain", "webhook only", { crons: [], webhookEnabled: true, active: true }),
  update("plain", "webhook filter", { eventFilters: { webhook: words("a") } }),
  update("plain", "git instead", { webhookEnabled: false, githubEnabled: true }),
  update("plain", "webhook again", { webhookEnabled: true }),
  update("plain", "filter without its trigger", { eventFilters: { chat: words("a") } }),
  update("plain", "watch filter", { eventFilters: { watch: words("a") } }),
  update("plain", "mail", { emailSenders: "domain" }),
  update("plain", "nothing at all", {
    crons: [],
    webhookEnabled: false,
    githubEnabled: false,
    messageProvider: null,
    emailSenders: null,
    watch: null,
  }),
  update("plain", "no events", { webhookEnabled: false, githubEnabled: false }),
  update("late", "wake", { name: "Woken" }),
  update("late", "off", { active: false }, BOB),
  update("late", "on", { active: true }, BOB),
  update("late", "a name", { name: "Mine" }, BOB),
  update("late", "undefined name", { active: false, notify: undefined }, BOB),
  update("soon", "zone", { timezone: "America/New_York" }),
  update("soon", "end only", { endsAt: "2099-04-01T00:00:00+07:00" }),
  update("soon", "end before it runs", { endsAt: "2099-01-01T00:00:00Z" }),
  update("events", "another chat", { messageProvider: "discord" }),
  update("events", "chat with a filter", {
    messageProvider: "slack",
    eventFilters: { chat: words("z") },
  }),
  update("events", "no mail", { emailSenders: null }),
  update("events", "same events", { subscriptions: [{ contains: ["x"], ...EVENT }] }),
  update("events", "more subscriptions", {
    subscriptions: [
      { kind: "webhook", contains: ["q"] },
      { ...EVENT, topic: "news" },
    ],
  }),
  update("events", "no subscriptions", { subscriptions: [] }),
  update("events", "a schedule instead", { subscriptions: [], crons: ["0 1 * * *"] }),
  update("unread", "a webhook", { webhookEnabled: true }),
  update("unread", "git with a filter", {
    githubEnabled: true,
    eventFilters: { git: words("a") },
  }),
  update("unread", "no webhook", { webhookEnabled: false }),
  update("model", "level", { thinkingLevel: "low" }),
  update("model", "same by another name", { modelProvider: "azure", modelId: "gpt-6-luna" }),
  update("model", "another", { modelId: "gpt-none" }),
  update("model", "half", { modelId: null }),
  update("model", "none", { modelProvider: null, modelId: null }),
  update("model", "level without a model", { thinkingLevel: "low" }),
  update("model", "openai", {
    modelProvider: "openai",
    modelId: "gpt-6-luna",
    thinkingLevel: "high",
  }),
  update("openai", "another", { modelId: "gpt-6-sol" }),
  update("openai", "unconnected", { modelProvider: "anthropic", modelId: "claude-opus-5" }),
  update("openai", "cli", { modelProvider: "claude-code", modelId: "a" }),
  update("watch", "name", { name: "Watched", inChat: true }),
  update("watch", "off", { active: false }),
  update("watch", "on", { active: true }),
  update("watch", "filter", { eventFilters: { watch: words("a") } }),
  update("watch", "a schedule", { crons: ["0 9 * * *"] }),
  update("watch", "end", { endsAt: LATER }),
  update("watch", "no watch", { watch: null }),
  update("watch", "a schedule instead", { watch: null, crons: ["0 9 * * *"], inChat: true }),
  update("watch", "another watch", { watch: { kind: "tool", tool: "nothing" }, crons: [] }, PASSED),
  update("tracked", "filter", { eventFilters: { watch: words("down") } }),
  update("tracked", "same filter", { eventFilters: { watch: words("down") } }),
  update("tracked", "subscriptions", { subscriptions: [{ kind: "webhook" }] }),
  update("tracked", "no filter", { eventFilters: {} }),
  update("tracked", "filter again", { eventFilters: { watch: words("up") } }),
  update("tracked", "a schedule instead", { watch: null, crons: ["0 9 * * *"] }),
  update("moved", "on", { active: true }),
  update("moved", "name", { name: "Moved on" }),
  update("unreadable watch", "name", { name: "Later" }),
  update("unreadable watch", "events", { webhookEnabled: true }),
  update("unreadable watch", "a schedule instead", { watch: null, crons: ["0 9 * * *"] }),
  update("once", "on", { active: true }),
  update("once", "on in the past", { active: true, runAt: "2020-01-01T00:00:00Z" }),
  update("once", "on at a time", { active: true, runAt: "2099-01-01T00:00:00+07:00" }),
  update("once", "on at another", { runAt: LATER }),
  update("once", "repeating", { crons: ["0 5 * * *"] }),
  update("once waiting", "off", { active: false }),
  update("once waiting", "end", { endsAt: LATER }),
  update("once over", "on", { active: true }),
  update("ending", "name", { name: "At its end" }),
  update("ending", "later end", { endsAt: "2099-06-01T00:00:00Z" }),
  update("approved", "computer", { useComputer: true, prompt: "Clean up" }),
  list("shared"),
  update("approved", "name", { name: "Still approved" }),
  update("approved", "computer again", { useComputer: true, prompt: "Clean up", name: "Again" }),
  update("approved", "prompt", { prompt: "Something else" }),
  update("approved", "computer without a prompt", { useComputer: true }),
  update("approved", "no computer", { useComputer: false }),
  update("in group", "computer", { useComputer: true, prompt: "Hi" }),
  update("guarded", "computer", { useComputer: true, prompt: "Hi" }),
  update("noisy", "computer", { useComputer: true, prompt: "Hi" }),
  update("noisy", "webhook", { webhookEnabled: true }),
  update("noisy", "chat", { messageProvider: "slack" }),
  update("in group", "name", { name: "n".repeat(300) }),
  update("before private", "on", { active: true }),
  update("group before private", "on", { active: true }),
  update("of ann in private", "on", { active: true }),
  update("of bob in private", "of another", { active: true }),
  update("of bob in private", "on", { active: true }, BOB),
  update("of bob", "computer", { useComputer: true, prompt: "Hi" }, BOB),
  update("shared but private", "on", { active: true }),
  update("quiet", "on", { active: true }),
  update("quiet", "mail", { emailSenders: "owner" }),
  update("by ann", "on", { active: true }),
  update("select", "on", { active: true }),
  update("of member", "on", { active: true }, BOB),
  update("of gone", "on", { active: true }),
  update("by gone", "on", { active: true }),
  update("old", "off", { active: false }),
  update("none", "on", { active: true }),
  update("plain", "empty name", { name: "" }),
  update("plain", "from elsewhere", { active: true }, { as: "cat" }),

  remove("remove one"),
  remove("remove one", { as: "ann" }),
  remove("remove two", BOB),
  remove("remove three", { as: "cat" }),
  remove("remove four"),
  remove("of bob"),
  remove("of bob in private"),
  remove("by ann"),
  remove("in group"),
  remove("shared but private"),
  remove("none"),
  ...NAMES.map((name) => list(name)),
  ...["shared", "own", "group", "member"].map(chat),
];

export const tables = ["routines", "events", "threads"];
export const queries = {
  messages: `SELECT to_jsonb(message) AS row FROM "messages" AS message
    JOIN "threads" AS thread ON thread."id" = message."threadId" WHERE thread."spaceId" LIKE $1`,
  jobs: `SELECT jsonb_build_object('task', task.identifier, 'key', job.key, 'attempts', job.max_attempts,
      'queue', job.job_queue_id, 'priority', job.priority, 'seconds', round(extract(epoch from job.run_at - now()) / 60),
      'payload', job.payload::jsonb - '__rakazoLog') AS row
    FROM graphile_worker._private_jobs AS job
    JOIN graphile_worker._private_tasks AS task ON task.id = job.task_id WHERE job.key LIKE 'routine:' || $1`,
};
