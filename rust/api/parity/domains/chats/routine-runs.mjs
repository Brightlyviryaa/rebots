// Routines that members run now, by hand and from a page.
import { createRequire } from "node:module";
import { ago } from "../../world.mjs";
import { seed as routines } from "./routines.mjs";

const { Client } = createRequire(new URL("../../../../../packages/db/", import.meta.url))("pg");
const { DATABASE_MIGRATION_URL } = process.env;
const json = (value) => JSON.stringify(value);
const file = (name, body) => `---\nname: ${name}\ndescription: About ${name}\n---\n${body}\n`;
const PLAYBOOK = {
  whenToUse: "On Mondays",
  inputs: ["A", "B"],
  steps: ["Open it", "Close it"],
  howToCheck: "Look",
  whatToReturn: "A list",
  approvalBoundaries: "Ask",
  failureHandling: "Stop",
};

export async function seed(world) {
  await routines(world);
  for (const bot of ["group", "own"])
    await world.insert("chat_group_members", {
      id: world.id(`in-group-${bot}`),
      groupId: world.id("routines-group-chat"),
      botId: world.id(`routines-${bot}`),
    });
  const skill = (name, body, extra = {}) =>
    world.insert("agent_skills", {
      id: world.id(`skill-${name}`),
      name,
      description: `About ${name}`,
      content: file(name, body),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      createdAt: ago(5),
      updatedAt: ago(5),
      ...extra,
    });
  await skill("Daily", "Do the daily.");
  await skill("Plugged", "Do as the plugin says.", { source: "plugin" });
  await skill("Shared plugin", "Do as the shared plugin says.", {
    source: "plugin",
    spaceId: null,
    userId: null,
    organizationId: world.id("org"),
  });

  const taught = (name, goal, playbook, extra = {}) =>
    world.insert("taught_skills", {
      id: world.id(`taught-${name || goal}`),
      spaceId: world.id("home"),
      botId: world.id("routines-shared"),
      userId: world.id("ann"),
      name,
      goal,
      status: "saved",
      playbook: json(playbook),
      updatedAt: ago(1),
      ...extra,
    });
  await taught("Weekly report", "Make it", PLAYBOOK);
  await taught("", `File the taxes ${"é".repeat(80)}`, { ...PLAYBOOK, inputs: [] });
  await taught("Ab", "Short", PLAYBOOK);
  await taught("Unsaved", "x", PLAYBOOK, { status: "draft" });
  await taught("Null", "x", null);
  await taught("Listed", "x", ["a"]);
  await taught("Textual", "x", "text");
  await taught("Odd", "x", {
    whenToUse: 1e21,
    inputs: [null, true, 1.0, [1, null, [2]], { a: 1 }],
    steps: "none",
    howToCheck: null,
    whatToReturn: { a: 1 },
    approvalBoundaries: false,
    failureHandling: [],
  });
  await taught("Bobs", "x", PLAYBOOK, { userId: world.id("bob") });
  await taught("Secret", "x", PLAYBOOK, { memberUserId: world.id("ann") });
  await taught("Private", "x", PLAYBOOK, {
    memberUserId: world.id("ann"),
    botId: world.id("routines-own"),
  });

  const routine = (name, prompt, of = "shared", extra = {}, person = "ann") =>
    world.insert("routines", {
      id: world.id(`routine-${name}`),
      spaceId: world.id("home"),
      botId: world.id(`routines-${of}`),
      userId: world.id(person),
      name: `Routine ${name}`,
      prompt,
      crons: ["0 9 * * *"],
      createdAt: ago(3),
      updatedAt: ago(1),
      ...extra,
    });
  const prompts = {
    mention: "Please @Daily and @Plugged now",
    start: "/Daily\nMore",
    plugin: "Use skill: Plugged",
    shared: "@Shared plugin!",
    organization: "@Shared plugin",
    builtin: "/grill me",
    weekly: "Run the weekly REPORT, then @Daily",
    taxes: `do File the taxes ${"É".repeat(80)}`,
    short: "run ab",
    unsaved: "run unsaved",
    null: "run null",
    listed: "run (listed)",
    textual: "run textual",
    odd: "run odd",
    bobs: "run bobs",
    secret: "run secret",
    unasked: "The weekly report is late",
    within: "Run the biweekly reports: weekly reporting",
    already: "Run taught skill: Weekly report",
    grün: "run weekly reportß and weekly report١, _weekly report_",
    verbs: "rerun weekly report",
    under: "run_weekly report",
  };
  for (const [name, prompt] of Object.entries(prompts)) await routine(name, prompt);
  await routine("private", "run private and secret", "own");
  await routine("private of bob", "run private", "own", {}, "bob");

  // Runs that a press may or may not stand behind.
  const running = async (
    name,
    prompt,
    extra = {},
    { bot = "shared", chat = bot, task = {} } = {},
  ) => {
    await routine(name, prompt, bot);
    await world.run(`press-${name}`, `routines-${bot}`, `chat-${chat}`, "ann", {
      status: "running",
      trigger: "routine",
      routineId: world.id(`routine-${name}`),
      createdAt: ago(0.5),
      ...extra,
    });
    const set = { routinePromptSnapshot: true, prompt, ...task };
    for (const [column, value] of Object.entries(set))
      await world.owner.query(`UPDATE "tasks" SET "${column}" = $2 WHERE "id" = $1`, [
        world.id(`task-press-${name}`),
        value,
      ]);
  };
  await running("pressed", "Work");
  await running("leased", "Work", { status: "leased" });
  await running("asking", "Work", { status: "waiting_input" });
  await running("scheduled", "Work", {}, { task: { routinePromptSnapshot: false } });
  await running("edited", "Work", {}, { task: { prompt: "Other work" } });
  await running("pressed by bob", "Work", { userId: world.id("bob") });
  await running("pinned", "Work", { modelPinned: true, modelProvider: "openai", modelId: "a" });
  await running("elsewhere", "Work", {}, { chat: "group" });
  const MODEL = { modelProvider: "openai", modelId: "gpt-6-luna", thinkingLevel: "low" };
  const PINNED = { modelPinned: true, ...MODEL };
  await running("unpinned", "Work");
  await running("model kept", "Work", { ...PINNED, createdAt: ago(2) });
  await running("model backup", "Work", { ...PINNED, modelId: "other" });
  await running("model before", "Work", { ...PINNED, modelId: "other", createdAt: ago(2) });
  await running("level", "Work", { ...PINNED, thinkingLevel: "high" });
  await running("no level", "Work", { ...PINNED, thinkingLevel: null });
  for (const name of [
    "unpinned",
    "model kept",
    "model backup",
    "model before",
    "level",
    "no level",
  ])
    await world.owner.query(
      `UPDATE "routines" SET "modelProvider" = $2, "modelId" = $3, "thinkingLevel" = $4 WHERE "id" = $1`,
      [
        world.id(`routine-${name}`),
        MODEL.modelProvider,
        MODEL.modelId,
        name === "no level" ? null : MODEL.thinkingLevel,
      ],
    );

  const page = (name, bot, extra = {}) =>
    world.insert("pages", {
      id: world.id(`page-${name}`),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      botId: bot && world.id(`routines-${bot}`),
      title: `Page ${name}`,
      currentVersion: 3,
      ...extra,
    });
  await page("shared", "shared");
  await page("own", "own", { memberUserId: world.id("ann") });
  await page("own-shared", "own");
  await page("open", "shared", { visibility: "space" });
  await page("of bob", "shared", { userId: world.id("bob") });
  await page("no bot", null);
  await page("group", "group");
  await page("in group", "group", { groupId: world.id("routines-group-chat") });
  await page("old", "old");
}

const press = (routine, clientNonce, extra = {}) => ({
  call: "routines/testRun",
  name: `press ${routine} ${clientNonce ?? ""} ${extra.as ?? ""} ${extra.name ?? ""}`,
  as: "ann",
  input: (world) => ({ routineId: world.id(`routine-${routine}`), clientNonce }),
  ...extra,
  // A press on a run that works already and one that starts another look the same but for the id.
  save: (world, answer) => {
    if (answer.runId) world.saved.run = answer.runId;
  },
});
const BOB = { as: "bob" };
const DRAWN = { drawn: /(?<="revision":")[0-9a-f]{64}(?=")/g };
/** What a member confirms, and that both APIs have them confirm the same. */
const ask = (page, routine, { version = 3, ...extra } = {}) => {
  const step = {
    call: "pages/routineAction",
    as: "ann",
    input: (world) => ({
      pageId: world.id(`page-${page}`),
      version,
      routineId: world.id(`routine-${routine}`),
    }),
    ...DRAWN,
    ...extra,
  };
  const name = `ask ${page} ${routine} ${version} ${extra.as ?? ""}`;
  return [
    {
      ...step,
      name,
      save: (world, { revision }) => {
        world.saved.revision = revision;
      },
    },
    {
      ...step,
      name: `${name} of the other`,
      crossed: true,
      before: undefined,
      save: (world, { revision }) => {
        if (revision !== world.saved.revision) throw new Error(`${name}: other revisions`);
      },
    },
  ];
};
const UUID = (number) => `00000000-0000-4000-8000-${String(number).padStart(12, "0")}`;
const run = (page, routine, { version = 3, key = 1, revision, ...extra } = {}) => ({
  call: "routines/runFromPage",
  name: `run ${page} ${routine} ${version} ${key} ${extra.name ?? ""}`,
  as: "ann",
  input: (world) => ({
    pageId: world.id(`page-${page}`),
    version,
    routineId: world.id(`routine-${routine}`),
    revision: revision ?? world.saved.revision ?? "0".repeat(64),
    clientNonce: UUID(key),
  }),
  ...extra,
});
const change = (table, id, set) => async (world) => {
  await world.owner.query(`UPDATE "${table}" SET ${set} WHERE "id" = $1`, [world.id(id)]);
};
/** Another transaction that holds the bot's row until `release`. */
const hold = async (world) => {
  world.saved.holder = new Client({ connectionString: DATABASE_MIGRATION_URL });
  await world.saved.holder.connect();
  await world.saved.holder.query("BEGIN");
  await world.saved.holder.query(`SELECT 1 FROM "bots" WHERE "id" = $1 FOR UPDATE`, [
    world.id("routines-shared"),
  ]);
};
const release = async (world) => {
  await world.saved.holder.query("ROLLBACK");
  await world.saved.holder.end();
};
const ALL = [
  ...["plain", "late", "events", "unread", "model", "openai", "watch", "tracked", "once over"],
  ...["approved", "in group", "of bob", "of bob in private", "of ann in private", "before private"],
  ...["group before private", "shared but private", "of gone", "by gone", "guarded", "quiet"],
  ...["of member", "select", "by ann", "noisy", "old", "none"],
];
const PROMPTS = [
  ...[
    "mention",
    "start",
    "plugin",
    "shared",
    "organization",
    "builtin",
    "weekly",
    "taxes",
    "short",
  ],
  ...["unsaved", "null", "listed", "textual", "odd", "bobs", "secret", "unasked", "within"],
  ...["already", "grün", "verbs", "under", "private"],
];
const WORKING = [
  ...["pressed", "leased", "asking", "scheduled", "edited", "pressed by bob", "pinned"],
  ...["elsewhere", "unpinned", "model kept", "model backup", "model before", "level", "no level"],
];

export const steps = [
  ...ALL.flatMap((name) => [press(name), press(name), press(name, undefined, BOB)]),
  press("plain", undefined, { as: "cat" }),
  ...PROMPTS.map((name) => press(name)),
  press("private of bob", undefined, BOB),
  press("mention", undefined, BOB),
  ...WORKING.map((name) => press(name)),

  press("plain", "one"),
  press("plain", "one", { name: "again" }),
  press("plain", "one", BOB),
  press("late", "one", { name: "of another routine" }),
  press("plain", ""),
  press("plain", "n".repeat(200)),
  press("plain", "n".repeat(201)),
  press("in group", "group"),
  press("in group", "group", {
    name: "after the group is gone",
    before: change("chat_groups", "routines-group-chat", `"archivedAt" = now()`),
  }),
  press("in group", undefined, { name: "after the group is gone" }),
  press("plain", undefined, {
    name: "edited",
    before: change("routines", "routine-plain", `"prompt" = 'Say hello again'`),
  }),
  press("plain", undefined, { name: "edited again" }),
  press("plain", undefined, {
    name: "with a model",
    before: change(
      "routines",
      "routine-plain",
      `"modelProvider" = 'openai', "modelId" = 'gpt-6-luna', "updatedAt" = now()`,
    ),
  }),
  press("plain", undefined, { name: "with a model again" }),

  ...["plain", "events", "watch", "model", "weekly", "mention", "approved", "of bob"].flatMap(
    (name) => ask("shared", name),
  ),
  ...ask("shared", "plain", { version: 2 }),
  ...ask("shared", "plain", BOB),
  ...ask("shared", "guarded"),
  ...ask("shared", "none"),
  ...ask("none", "plain"),
  ...["open", "of bob", "no bot"].flatMap((name) => ask(name, "plain")),
  ...ask("old", "old"),
  ...ask("in group", "in group"),
  ...ask("group", "in group"),
  ...["of ann in private", "before private", "private"].flatMap((name) => ask("own", name)),
  ...ask("own-shared", "before private"),

  ...ask("shared", "weekly"),
  run("shared", "weekly", { key: 100 }),
  run("shared", "weekly", { key: 100, name: "again" }),
  run("shared", "weekly", { key: 101 }),
  run("shared", "weekly", { key: 100, revision: "1".repeat(64), name: "with another revision" }),
  run("shared", "weekly", { key: 100, as: "bob" }),
  run("shared", "weekly", { revision: "1".repeat(64) }),
  run("shared", "weekly", { version: 2 }),
  run("shared", "weekly", { version: 0 }),
  run("shared", "events"),
  run("shared", "weekly", {
    name: "with a skill that changed",
    before: change("agent_skills", "skill-Daily", `"content" = 'Something else'`),
  }),
  ...ask("shared", "weekly"),
  run("shared", "weekly", { key: 102 }),
  run("shared", "weekly", {
    key: 102,
    name: "of a page that was published again",
    before: change("pages", "page-shared", `"currentVersion" = 4`),
  }),
  run("shared", "weekly", { name: "for a page that was published again" }),
  ...ask("shared", "weekly", { version: 4 }),
  run("shared", "weekly", { version: 4, name: "while the bot changes", before: hold }),
  run("shared", "weekly", { version: 4, name: "after the bot changed", before: release }),
  ...ask("own", "of ann in private"),
  run("own", "of ann in private"),
  run("own", "private"),
  ...ask("own", "private"),
  run("own", "private"),
];

export const tables = ["runs", "tasks"];
export const requests = (world) => world.open("task", "prompt").sort();
