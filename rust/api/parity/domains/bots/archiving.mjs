// Bots that are put away with their work, routines and computers, and brought back.
import { text } from "../../blocks.mjs";
import {
  atWork,
  queries as byChat,
  tables as byOwner,
  chats,
  requests,
  run,
  said,
} from "../../chats.mjs";
import { queries as byComputer, computer, lease } from "../../computers.mjs";
import { ago, DAY, NOW } from "../../world.mjs";

export { requests };
export const tables = [...byOwner, "bots", "routines", "taught_skills"];
export const queries = {
  ...byChat,
  ...byComputer,
  jobs: `SELECT jsonb_build_object('key', job.key, 'task', task.identifier, 'payload', (job.payload::jsonb
      - '__rakazoLog'), 'at', CASE WHEN task.identifier = 'routine.wakeup' THEN job.run_at END) AS row
    FROM graphile_worker._private_jobs AS job
    JOIN graphile_worker._private_tasks AS task ON task.id = job.task_id
    WHERE job.key LIKE 'routine:' || $1 OR job.key LIKE 'meeting-calendar:retire:' || $1`,
  rules: `SELECT to_jsonb(rule) AS row FROM "meeting_calendar_rules" AS rule WHERE rule."connectionId" LIKE $1`,
  bookings: `SELECT to_jsonb(booked) AS row FROM "meeting_calendar_bookings" AS booked WHERE booked."connectionId" LIKE $1`,
};

const SPACE = "attic";
const HI = said("sue", text("Hi"));
const SAM = { as: "sam" };
const SID = { as: "sid" };
const HANDED = { native: false };
const AWAY = { archivedAt: ago(1) };
const works = (more = {}, chat = {}) => ({
  messages: [HI],
  runs: { run: run("running", more) },
  ...chat,
});
const CHATS = {
  ...atWork("sue", "sam"),
  rests: { messages: [HI], owner: { pinned: true } },
  "is away": { owner: { ...AWAY, pinned: true } },
  "of sue": {},
  "for sam to change": { owner: { spaceRole: "editor" } },
  "for sam to use": { owner: { spaceRole: "user" } },
  private: { owner: { conversationMode: "private" }, member: "sam", messages: [HI] },
  hidden: { owner: { access: "selected" } },
  "shown to sam": { owner: { access: "selected" } },
  "private and hidden": { owner: { access: "selected", conversationMode: "private" } },
  "of the owner": {},
  "has routines": works({ trigger: "routine", routine: true }),
  "is shared": {},
  meets: {},
  "is held": works({ leaseOwner: "worker", leaseExpiresAt: ago(-1) }),

  "own computer off": works(),
  "own computer starting": {},
  "own computer broken": {},
  "own computer on": works(),
  "own computer on for nobody": {},
  "team computer on": works(),
  "team computer off": works(),
  "team computer unknown": works(),
  "members computer on": {},
  "members computer off": {},
  "screen held": {},
  "screen of another": {},
  "shows a lesson": {},
  "showed a lesson": {},

  "back at rest": { owner: AWAY },
  "back for sam": { owner: { ...AWAY, spaceRole: "editor" } },
  "back shared": { owner: AWAY },
  "back with a computer": { owner: AWAY },
  "back with one too many": { owner: AWAY },
  "back with a shared one": { owner: AWAY },
  "back with routines": { owner: AWAY },
  "back already": {},
  "back hidden": { owner: { ...AWAY, access: "selected" } },
};
const { named, seed: add, step } = chats({ space: SPACE, owner: "ivy", all: CHATS });
const id = (world, name) => world.id(named(name));

/** Routines by name: the bot, whose it is, and what it holds. */
const ROUTINES = {
  daily: ["has routines", "ivy", {}],
  paused: ["has routines", "ivy", { active: false }],
  "of sam": ["has routines", "sam", { memberUserId: "sam" }],
  once: ["has routines", "ivy", { crons: ["@once 2030-01-01T00:00"] }],
  yearly: ["back with routines", "ivy", {}],
  zoned: ["back with routines", "ivy", { timezone: "Asia/Jakarta" }],
  nowhere: ["back with routines", "ivy", { timezone: "Nowhere" }],
  several: ["back with routines", "ivy", { crons: ["@once 2030-01-01T00:00", "0 9 1 1 *", "x"] }],
  "gone by": ["back with routines", "ivy", { crons: ["@once 2030-01-01T00:00"] }],
  broken: ["back with routines", "ivy", { crons: ["not a time"] }],
  timeless: ["back with routines", "ivy", { crons: [] }],
  never: ["back with routines", "ivy", { crons: ["0 0 30 2 *"] }],
  watching: ["back with routines", "ivy", { crons: [], watch: '{"kind":"feed"}' }],
  "watching nothing": ["back with routines", "ivy", { watch: "null" }],
  on: ["back with routines", "ivy", { active: true, nextRunAt: new Date(NOW + 9 * DAY) }],
  unmarked: ["back with routines", "ivy", { resumeOnRestore: false }],
  "of sue": ["back with routines", "sue", {}],
  "sams own": ["back for sam", "sam", {}],
  "ivys own": ["back for sam", "ivy", {}],
  left: ["back already", "ivy", {}],
};

export async function seed(world) {
  for (const person of ["ivy", "sue", "sam", "sid", "zoe"]) await world.person(person);
  await world.organization("attic-org", {
    ...{ sue: "owner", ivy: "member", sam: "member", sid: "member" },
  });
  await world.organization("zoes-org", { zoe: "owner" });
  await world.space(SPACE, "attic-org", ["ivy", "sue", "sam", "sid"], { isDefault: true });
  await world.space("zoes", "zoes-org", ["zoe"], { isDefault: true });
  await world.owner.query(`UPDATE "space_members" SET "role" = 'owner' WHERE "id" = $1`, [
    world.id(`${SPACE}-sue`),
  ]);
  for (const person of ["ivy", "sue", "sam", "sid"])
    await world.session(person, person, "attic-org");
  await world.session("zoe", "zoe", "zoes-org");
  const sealed = await add(world);
  await world.owner.query(`UPDATE "bots" SET "userId" = $2 WHERE "id" = $1`, [
    id(world, "of the owner"),
    world.id("sue"),
  ]);
  for (const [name, person, role] of [
    ["shown to sam", "sam", "editor"],
    ["private and hidden", "sam", "editor"],
    ["back hidden", "sid", "user"],
  ])
    await world.insert("bot_members", {
      ...{ spaceId: world.id(SPACE), botId: id(world, name), userId: world.id(person), role },
    });

  for (const [name, [bot, person, { memberUserId, ...columns }]] of Object.entries(ROUTINES)) {
    const isBack = bot.startsWith("back");
    const routine = world.id(`attic-routine-${name.replaceAll(" ", "-")}`);
    await world.insert("routines", {
      ...{ id: routine, spaceId: world.id(SPACE), botId: id(world, bot), name, prompt: "Work" },
      ...{ userId: world.id(person), crons: ["0 9 1 1 *"], active: !isBack, updatedAt: ago(1) },
      ...(isBack ? { resumeOnRestore: true } : { nextRunAt: new Date(NOW + 9 * DAY) }),
      ...(memberUserId && { memberUserId: world.id(memberUserId) }),
      ...columns,
    });
  }
  for (const bot of ["is shared", "back shared"])
    await world.insert("bot_template_shares", {
      ...{ id: world.id(`share-${named(bot)}`), templateId: world.id(`share-${named(bot)}`) },
      ...{ botId: id(world, bot), userId: world.id("ivy"), version: 1, template: "{}" },
      updatedAt: ago(1),
    });

  // Meetings the bot was to join.
  for (const [person, bot] of [
    ["ivy", "meets"],
    ["sam", "meets"],
    ["sue", "of sue"],
  ]) {
    const connectionId = world.id(`calendar-${person}`);
    const of = { spaceId: world.id(SPACE), userId: world.id(person), provider: "recall" };
    await world.insert("meeting_calendar_connections", { id: connectionId, ...of });
    await world.insert("meeting_calendar_rules", {
      ...{ connectionId, scope: "calendar", targetId: "all", botId: id(world, bot) },
    });
    for (const [eventId, startsAt] of [
      ["past", ago(1)],
      ["next", ago(-1)],
    ]) {
      const sessionId = world.id(`meeting-${person}-${eventId}`);
      await world.insert("meeting_sessions", {
        ...{ id: sessionId, ...of, botId: id(world, bot), platform: "zoom" },
        ...{ status: "scheduled", expiresAt: ago(-3) },
      });
      await world.insert("meeting_calendar_bookings", {
        ...{ connectionId, eventId, sessionId, startsAt, configDigest: "digest" },
      });
    }
  }

  const on = { providerRef: "ref", state: "running", runningSince: ago(0.1) };
  const awake = { awakeUntil: ago(-1), lastForegroundAt: ago(0.1) };
  const own = (name, columns) => computer(world, SPACE, "ivy", named(name), columns);
  await own("own computer off", { ...awake, providerRef: "ref", state: "suspended" });
  await own("own computer starting", { ...awake, state: "starting" });
  await own("own computer broken", { ...awake, providerRef: "ref", state: "quarantined" });
  await own("own computer on", on);
  await own("own computer on for nobody", { ...on, providerRef: null });
  const team = (name, columns) =>
    computer(world, SPACE, "ivy", name, { scope: "team", scopeKey: world.id(name), ...columns });
  await team("team-on", on);
  await team("team-off", { ...on, state: "stopped" });
  await team("team-unknown", { state: "running" });
  const member = (name, columns) =>
    computer(world, SPACE, "sam", named(name), {
      ...{ scope: "member", memberBotId: id(world, name) },
      ...{ scopeKey: `member:${id(world, name)}:${world.id("sam")}`, ...columns },
    });
  await member("members computer on", on);
  await member("members computer off", { ...on, state: "stopped" });
  const uses = (name, computer) =>
    world.owner.query(`UPDATE "bots" SET "computerId" = $2 WHERE "id" = $1`, [
      id(world, name),
      world.id(`computer-${computer}`),
    ]);
  for (const name of Object.keys(CHATS).filter((name) => name.startsWith("own computer")))
    await uses(name, named(name));
  for (const state of ["on", "off", "unknown"])
    await uses(`team computer ${state}`, `team-${state}`);
  for (const name of ["own computer off", "own computer on"])
    await lease(world, named(name), named(name), `${named(name)}-run`);
  await lease(world, "team-off", named("team computer off"), `${named("team computer off")}-run`);
  await lease(world, "team-off", named("rests"), "gone");

  // Screens that people hold, and what they show there.
  const held = (name, bot, extra = {}) => ({
    ...{ controlHolder: "user", controlLeaseId: world.id(`control-${named(name)}`) },
    ...{ controlUserId: world.id("sam"), controlLeaseExpiresAt: ago(-0.01), controlFence: 4 },
    ...{ controlBotId: id(world, bot), ...extra },
  });
  await team("screen-held", held("screen held", "screen held"));
  await team("screen-of-another", held("screen of another", "of sue"));
  await uses("screen of another", "screen-of-another");
  await team("lesson", held("shows a lesson", "shows a lesson"));
  await team("no-lesson", held("showed a lesson", "showed a lesson"));
  for (const [name, status] of [
    ["shows a lesson", "recording"],
    ["showed a lesson", "draft"],
  ])
    await world.insert("taught_skills", {
      ...{
        id: world.id(`lesson-${named(name)}`),
        spaceId: world.id(SPACE),
        botId: id(world, name),
      },
      ...{ userId: world.id("sam"), goal: "Show it", status, updatedAt: ago(1) },
      recording: JSON.stringify({
        ...{ events: [], snapshots: [] },
        controlLeaseId: world.id(`control-${named(name)}`),
      }),
    });

  // Sam has as many computers as anyone may have in use.
  for (const at of [0, 1, 2, 3, 4]) {
    await computer(world, SPACE, "sam", `used-${at}`);
    await world.bot(`used-${at}`, "sam", SPACE, { computerId: world.id(`computer-used-${at}`) });
  }
  await own("back with a computer", {});
  await uses("back with a computer", named("back with a computer"));
  await computer(world, SPACE, "sam", named("back with one too many"));
  await uses("back with one too many", named("back with one too many"));
  await uses("back with a shared one", "used-0");
  world.seal(sealed);
}
const act = (call, name, extra) => step(`bots/${call}`, name, () => ({}), { as: "ivy", ...extra });
const archive = (name, extra) => act("archive", name, extra);
const restore = (name, extra) => act("restore", name, extra);

const LIST = { call: "bots/list", name: "bots/list", as: "ivy", input: () => undefined };

export const steps = [
  ...Object.keys(atWork("sue", "sam")).map((name) => archive(name)),
  archive("rests"),
  archive("rests"),
  archive("is away"),
  archive("of sue", SAM),
  archive("of sue", { as: "sue" }),
  archive("for sam to change", SAM),
  archive("for sam to use", SAM),
  archive("private", SAM),
  archive("private"),
  archive("hidden", SAM),
  archive("hidden", { as: "sue" }),
  archive("shown to sam", SAM),
  archive("shown to sam", SID),
  archive("private and hidden", SAM),
  archive("private and hidden", SID),
  archive("private and hidden", { as: "sue" }),
  archive("of the owner"),
  archive("of the owner", { as: "sue" }),
  archive("rests", { as: "zoe" }),
  archive("nobodys"),
  archive("has routines"),
  archive("is shared"),
  archive("meets"),
  archive("is held"),
  archive("own computer off"),
  archive("own computer starting"),
  archive("own computer broken"),
  archive("own computer on", HANDED),
  archive("own computer on for nobody"),
  archive("team computer on", HANDED),
  archive("team computer off"),
  archive("team computer unknown"),
  archive("members computer on", HANDED),
  archive("members computer off"),
  archive("screen held"),
  archive("screen of another"),
  archive("shows a lesson", HANDED),
  archive("showed a lesson"),

  restore("back at rest"),
  restore("back at rest"),
  restore("back for sam", SAM),
  restore("back for sam", { as: "sue" }),
  restore("back shared"),
  restore("back with a computer"),
  restore("back with one too many"),
  restore("back with a shared one"),
  restore("back with routines"),
  restore("back with routines", { as: "sue" }),
  restore("back already"),
  restore("back hidden", SID),
  restore("back hidden", SAM),
  restore("back hidden"),
  restore("rests"),
  restore("has routines"),
  restore("back at rest", { as: "zoe" }),
  restore("nobodys"),
  // One of the bots has no chat yet.
  LIST,
  {
    ...{ ...LIST, name: "bots/list with a chat for each" },
    before: (world) =>
      world.owner.query(
        `INSERT INTO "threads" ("id", "spaceId", "userId", "botId")
         SELECT bot."id" || '-late', bot."spaceId", bot."userId", bot."id" FROM "bots" AS bot
         WHERE bot."id" LIKE $1`,
        [`${world.id("used-")}%`],
      ),
  },
  { ...LIST, call: "bots/listArchived", name: "bots/listArchived" },
];
