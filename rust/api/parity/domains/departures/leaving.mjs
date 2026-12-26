// People who leave a Space or are taken out of it, and what becomes of all they made there.
import {
  belongings,
  browser,
  queries as byBrowser,
  owns,
  tables as theirs,
} from "../../belongings.mjs";
import { text } from "../../blocks.mjs";
import { atWork, tables as byOwner, chats, endingTogether, run, said } from "../../chats.mjs";
import { computer, lease } from "../../computers.mjs";
import { ago, DAY, NOW } from "../../world.mjs";

export const { requests } = endingTogether;
export const tables = [
  ...theirs,
  ...byOwner,
  "bots",
  "routines",
  "audit_events",
  "security_events",
];
export const queries = {
  ...endingTogether.queries,
  ...byBrowser,
  // The TypeScript API deletes a computer itself that nobody has any more.
  computers: `SELECT to_jsonb(computer) - 'homeRevision' AS row FROM "computers" AS computer
    WHERE computer."spaceId" LIKE $1 AND computer."scopeKey" NOT LIKE 'retired:%'`,
  leases: `SELECT to_jsonb(lease) - 'expiresAt' || jsonb_build_object('left', lease."expiresAt" > '1970-01-01')
    AS row FROM "computer_execution_leases" AS lease JOIN "computers" AS computer ON computer."id" = lease."computerId"
    WHERE lease."computerId" LIKE $1 AND computer."scopeKey" NOT LIKE 'retired:%'`,
  attempts: `SELECT to_jsonb(attempt) AS row FROM "attempts" AS attempt WHERE attempt."id" LIKE $1`,
  members: `SELECT to_jsonb(placed) AS row FROM "chat_group_members" AS placed WHERE placed."groupId" LIKE $1`,
  jobs: `SELECT jsonb_build_object('task', task.identifier, 'key', job.key, 'payload', job.payload::jsonb - '__rakazoLog') AS row
    FROM graphile_worker._private_jobs AS job JOIN graphile_worker._private_tasks AS task ON task.id = job.task_id
    WHERE job.payload::text LIKE '%' || $1 AND task.identifier <> 'computer.member-cleanup'`,
};

const HI = said("nick", text("Hi"));
const HANDED = { native: false };
/** The chats lena leaves behind in `full`. */
const OWN = {
  ...atWork("lena", "nick"),
  rests: { messages: [HI] },
  "in a section": { messages: [HI] },
  "in the same section": {},
  private: { owner: { conversationMode: "private" }, member: "lena", messages: [HI] },
  team: { group: ["rests", "own"], messages: [HI], runs: { run: run("running", { of: "own" }) } },
  "team in the same section": { group: ["rests", "in a section"] },
  "beside another": { side: true },
};
/** Those of nick, where lena worked too. */
const OTHERS = {
  "of nick": { messages: [HI], runs: { run: run("running", { person: "lena" }) } },
  "private of nick": { owner: { conversationMode: "private" }, member: "lena", messages: [HI] },
  "used by lena": {
    messages: [HI],
    runs: { run: run("waiting_input", { person: "lena" }), other: run("queued") },
    events: [
      ["run", "thread.progress", { text: "On it" }],
      ["run", "thread.meta", { activity: { thinking: true } }],
      ["other", "thread.progress", { text: "Other" }],
    ],
  },
};
const full = chats({ space: "full", owner: "lena", all: OWN });
const beside = chats({ space: "full", owner: "nick", all: OTHERS });
const id = (world, name) => world.id(full.named(name));

/** The Spaces the rules are tried in: who owns each, and who else is there. */
const SPACES = {
  taken: ["mia", "lena", "nick"],
  "co-owned": ["mia", "lena", "nick"],
  held: ["mia", "lena"],
  "held-before": ["mia", "lena"],
  "held-by-another": ["mia", "lena", "nick"],
  busy: ["mia", "lena"],
  idle: ["mia", "lena"],
  paired: ["mia", "lena"],
  "paired-before": ["mia", "lena"],
  "paired-by-another": ["mia", "lena"],
  "paired-running": ["mia", "lena"],
  "with-teams": ["mia", "lena"],
  asleep: ["mia", "lena"],
  going: ["mia", "lena"],
  only: ["mia", "gus"],
  first: ["mia", "gus", "greg"],
  second: ["mia", "greg"],
  third: ["mia", "greg"],
  "yans-own": ["yan"],
  "yans-second": ["yan"],
  "yans-visit": ["mia", "yan"],
};

/** Lena's tools, by what makes them available elsewhere. */
async function shared(world) {
  const own = { spaceId: world.id("full"), userId: world.id("lena") };
  const updatedAt = ago(1);
  const chosen = async (table, column, item, spaces) => {
    for (const space of spaces)
      await world.insert(table, {
        ...{ [column]: item, spaceId: world.id(space), userId: own.userId },
      });
  };
  const server = async (slug, { spaces = [], home = "full", ...extra } = {}) => {
    const row = `server-${home}-${slug}`;
    await world.insert("mcp_servers", {
      ...{ id: world.id(row), ...own, spaceId: world.id(home), slug, name: slug },
      ...{ transport: "streamable_http", updatedAt, ...extra },
    });
    await chosen("mcp_server_spaces", "serverId", world.id(row), spaces);
  };
  const skill = async (name, { spaces = [], home = "full", as = name, ...extra } = {}) => {
    const row = `skill-${home}-${name}`;
    await world.insert("agent_skills", {
      ...{ id: world.id(row), ...own, spaceId: world.id(home), name: as },
      ...{ description: "d", content: "c", updatedAt, ...extra },
    });
    await chosen("agent_skill_spaces", "skillId", world.id(row), spaces);
  };
  const plugin = async (name, { spaces = [], servers = [], skills = [], ...extra } = {}) => {
    const row = `plugin-${name}`;
    await world.insert("capability_installs", {
      ...{ id: world.id(row), ...own, kind: "plugin", name, source: `x/${name}`, ...extra },
    });
    await chosen("capability_install_spaces", "installId", world.id(row), spaces);
    for (const slug of servers) await server(slug, { installId: world.id(row), allSpaces: true });
    for (const [at, as] of skills.entries())
      await skill(`${name}-${at}`, { as, installId: world.id(row), allSpaces: true });
  };
  await server("everywhere", { allSpaces: true });
  await server("everywhere-taken", { allSpaces: true });
  await server("everywhere-taken", { home: "lenas-home" });
  await server("chosen", { spaces: ["taken", "lenas-second", "full"] });
  await server("chosen-one", { spaces: ["lenas-second"] });
  await server("chosen-taken", { spaces: ["lenas-second"] });
  await server("chosen-taken", { home: "lenas-second" });
  await server("chosen-going", { spaces: ["lenas-going"] });
  await server("only-here", { spaces: ["full"] });
  await server("nowhere");
  await skill("everywhere", { allSpaces: true });
  await skill("Taken Élan", { allSpaces: true });
  await skill("TAKEN éLAN", { home: "lenas-home" });
  await skill("chosen", { spaces: ["lenas-second", "lenas-going"] });
  await skill("nowhere");
  await plugin("whole", { allSpaces: true, servers: ["part-1", "part-2"], skills: ["Part"] });
  await plugin("server-taken", { allSpaces: true, servers: ["part-3", "part-4"] });
  await server("part-4", { home: "lenas-home" });
  await plugin("skill-taken", {
    allSpaces: true,
    servers: ["part-5"],
    skills: ["Part 6", "Part 7"],
  });
  await skill("part 7", { home: "lenas-home" });
  await plugin("chosen", { spaces: ["lenas-second"], servers: ["part-8"], skills: [] });
  await plugin("empty", { allSpaces: true });
  await plugin("nowhere", { servers: ["part-9"] });
  // Nick's bot uses one of hers, and hers one of nick's.
  const uses = (name, person, bot, serverId) =>
    world.insert("bot_mcp_servers", {
      ...{ id: world.id(`uses-${name}`), spaceId: own.spaceId, userId: world.id(person) },
      ...{ botId: world.id(bot), serverId: world.id(serverId), updatedAt },
    });
  await uses("hers", "nick", beside.named("of nick"), "server-full-everywhere");
  await uses("nicks", "lena", full.named("rests"), "full-nick-server");
  await uses("nicks-own", "nick", full.named("rests"), "full-nick-server");
}

export async function seed(world) {
  for (const person of ["olga", "mia", "nick", "lena", "gus", "greg", "yan"])
    await world.person(person);
  await world.organization("firm", {
    ...{ olga: "owner", mia: "member", nick: "member", lena: "member", yan: "member" },
    ...{ gus: "guest", greg: "guest" },
  });
  await world.organization("lenas", { lena: "owner" });
  await world.space("lobby", "firm", ["olga", "mia", "nick"], { isDefault: true });
  await world.space("full", "firm", ["mia", "nick", "lena"]);
  await owns(world, "full", "mia");
  for (const [space, people] of Object.entries(SPACES)) {
    await world.space(space, "firm", people);
    await owns(world, space, people[0]);
  }
  await owns(world, "co-owned", "nick");
  await world.space("lenas-home", "lenas", ["lena"], { isDefault: true });
  await world.space("lenas-second", "lenas", ["lena"]);
  await world.space("lenas-going", "lenas", ["lena"], { deletingAt: ago(1) });
  for (const space of ["lenas-home", "lenas-second", "lenas-going"])
    await owns(world, space, "lena");
  await world.owner.query(`UPDATE "spaces" SET "pausedAt" = $2 WHERE "id" = $1`, [
    world.id("asleep"),
    ago(1),
  ]);
  for (const space of ["going", "second"])
    await world.owner.query(`UPDATE "spaces" SET "deletingAt" = $2 WHERE "id" = $1`, [
      world.id(space),
      ago(1),
    ]);
  for (const person of ["olga", "mia", "nick", "lena", "gus", "greg", "yan"])
    await world.session(person, person, "firm");

  const sealed = [...(await full.seed(world)), ...(await beside.seed(world))];
  await belongings(world, "full", "lena", full.named("rests"));
  await belongings(world, "full", "nick", beside.named("of nick"));
  await shared(world);
  const nicks = [beside.named("of nick"), "nick"];
  for (const [name, bot, person, extra] of [
    ["plain", id(world, "rests"), "lena", {}],
    ["asleep", id(world, "rests"), "lena", { active: false, resumeOnRestore: true }],
    [
      "watches-tool",
      id(world, "rests"),
      "lena",
      { watch: { kind: "tool", installId: "i", installName: "n", tool: "t", routeKey: "r" } },
    ],
    [
      "watches-tool-bare",
      id(world, "rests"),
      "lena",
      { watch: { kind: "tool", z: { installId: 1 }, a: 1 } },
    ],
    [
      "watches-feed",
      id(world, "rests"),
      "lena",
      { watch: { kind: "feed", installId: "i" }, crons: [] },
    ],
    ["watches-null", id(world, "rests"), "lena", { watch: "null" }],
    [
      "in-private",
      world.id(beside.named("private of nick")),
      "lena",
      { memberUserId: world.id("lena") },
    ],
    ["of-nick", world.id(nicks[0]), "nick", {}],
    ["of-nick-in-private", id(world, "private"), "lena", { memberUserId: world.id("nick") }],
  ])
    await world.insert("routines", {
      ...{ id: world.id(`routine-${name}`), spaceId: world.id("full"), botId: bot, name },
      ...{ userId: world.id(person), prompt: "Work", crons: ["0 9 1 1 *"], updatedAt: ago(1) },
      ...{ active: true, nextRunAt: new Date(NOW + 9 * DAY), accountFailures: 2, ...extra },
      watchState: { seen: 1 },
    });

  const section = (person, name, position, more = {}) =>
    world.insert("bot_sections", {
      ...{
        id: world.id(`section-${person}-${position}`),
        spaceId: world.id("full"),
        name,
        position,
      },
      ...{ userId: world.id(person), createdAt: ago(2), updatedAt: ago(1), ...more },
    });
  await section("mia", "Work", 4);
  await section("mia", "Home", 1);
  await section("lena", "Mine", 3);
  await section("lena", "Work", 2);
  await section("lena", "work", 1);
  await section("nick", "Work", 9);
  for (const [table, name, at] of [
    ["bots", "in a section", 3],
    ["bots", "in the same section", 2],
    ["chat_groups", "team", 3],
    ["chat_groups", "team in the same section", 2],
  ])
    await world.owner.query(`UPDATE "${table}" SET "sectionId" = $2 WHERE "id" = $1`, [
      id(world, name),
      world.id(`section-lena-${at}`),
    ]);
  for (const [name, status] of [
    ["own-run", "running"],
    ["queued-run", "failed"],
    ["others-run", "running"],
  ])
    await world.insert("attempts", {
      ...{ id: world.id(`attempt-${name}`), runId: world.id(`full-${name}`), fence: 1, status },
    });
  for (const person of ["lena", "nick"])
    for (const name of ["rests", "own"])
      await world.insert("thread_reads", {
        ...{ threadId: world.id(`${full.named(name)}-chat`), spaceId: world.id("full") },
        ...{ userId: world.id(person), unread: true },
      });

  // Computers that are off: each kind, and what is done with them.
  const team = (space, person, extra = {}) =>
    computer(world, space, person, `${space}-${person}-team`, {
      ...{ scope: "team", scopeKey: `team:${world.id(space)}:${world.id(person)}`, ...extra },
    });
  await team("full", "lena");
  await computer(world, "full", "lena", full.named("rests"));
  await computer(world, "full", "lena", beside.named("private of nick"), {
    ...{ scope: "member", memberBotId: world.id(beside.named("private of nick")) },
    scopeKey: `member:${world.id(beside.named("private of nick"))}:${world.id("lena")}`,
  });
  await computer(world, "full", "nick", full.named("private"), {
    ...{ scope: "member", memberBotId: id(world, "private") },
    scopeKey: `member:${id(world, "private")}:${world.id("nick")}`,
  });
  await lease(world, full.named("rests"), full.named("own"), `${full.named("own")}-run`);
  await lease(world, "full-lena-team", full.named("others"), `${full.named("others")}-run`);
  await team("with-teams", "lena");
  await team("with-teams", "mia");

  const on = { providerRef: "ref", state: "running", runningSince: ago(0.1) };
  const held = { controlHolder: "user", controlLeaseId: "lease", controlFence: 4 };
  const until = { controlLeaseExpiresAt: ago(-0.01) };
  await team("held", "mia", { ...held, ...until, controlUserId: world.id("lena") });
  await team("held-before", "lena", { ...held, ...until });
  await team("held-by-another", "lena", { ...held, ...until, controlUserId: world.id("nick") });
  for (const [space, columns] of [
    ["busy", on],
    ["idle", { ...on, providerRef: null }],
  ]) {
    await team(space, "lena", columns);
    await world.bot(`${space}-bot`, "lena", space);
    await world.thread(`${space}-chat`, `${space}-bot`, {
      ...{ spaceId: world.id(space), userId: world.id("lena") },
    });
    await world.run(`${space}-run`, `${space}-bot`, `${space}-chat`, "lena", {
      ...{ spaceId: world.id(space), status: "running" },
    });
    await lease(world, `${space}-lena-team`, `${space}-bot`, `${space}-run`);
  }

  await browser(world, "paired", "lena", "laptop");
  await browser(world, "paired", "lena", "old", { revokedAt: ago(1) });
  await browser(world, "paired-by-another", "mia", "laptop");
  await team("paired", "mia", { ...on, state: "stopped" });
  await browser(world, "paired-before", "lena", "old", { revokedAt: ago(1) });
  await team("paired-before", "mia", on);
  await browser(world, "paired-running", "lena", "laptop");
  await team("paired-running", "mia", on);
  world.seal(sealed);
}

const at = (call, as, spaceId, input, { here, name = "", ...extra } = {}) => ({
  call: `spaces/members/${call}`,
  name: `${call} ${as} ${spaceId} ${JSON.stringify(input) ?? ""} ${here ?? ""} ${name}`,
  as,
  input: (world) => ({
    spaceId: world.id(spaceId),
    ...(input && { userId: world.id(input) }),
  }),
  ...(here && { headers: (world) => ({ "x-rakazo-space-id": world.id(here) }) }),
  ...extra,
});
const leave = (as, space, extra) => at("leave", as, space, undefined, extra);
const remove = (as, space, person, extra) => at("remove", as, space, person, extra);
/** The Rust API leaves the computer of a chat that ended to a worker. */
async function retired(world) {
  const { rows } = await world.owner.query(
    `SELECT 1 FROM graphile_worker._private_jobs AS job JOIN "computers" AS computer
      ON job.key = 'computer.member-cleanup:' || computer."id"
        AND job.payload->>'computerId' = computer."id" AND job.payload->>'spaceId' = computer."spaceId"
        AND job.payload->>'userId' = computer."userId" AND job.max_attempts = 20 AND job.run_at <= now()
      WHERE computer."id" = $1 AND computer."scopeKey" = 'retired:' || $1 AND computer."memberBotId" IS NULL`,
    [world.id(`computer-${beside.named("private of nick")}`)],
  );
  if (rows.length !== 1) throw new Error("no worker deletes the computer of a chat that ended");
}

export const steps = [
  // Who may.
  remove("nick", "taken", "lena"),
  remove("lena", "taken", "lena"),
  remove("olga", "taken", "lena"),
  remove("mia", "taken", "mia"),
  remove("mia", "taken", "olga"),
  remove("mia", "taken", "nobody"),
  remove("mia", "nowhere", "lena"),
  remove("mia", "co-owned", "nick"),
  remove("mia", "asleep", "lena"),
  remove("gone", "taken", "lena", HANDED),
  leave("mia", "taken"),
  leave("nick", "co-owned"),
  leave("olga", "taken"),
  leave("lena", "asleep"),
  leave("lena", "nowhere"),

  leave("lena", "full", { after: retired }),
  leave("lena", "full"),
  remove("mia", "taken", "lena"),
  remove("mia", "taken", "lena"),
  remove("nick", "co-owned", "lena", { here: "taken" }),
  leave("lena", "going"),
  leave("lena", "held", HANDED),
  leave("lena", "held-before", HANDED),
  leave("lena", "held-by-another"),
  leave("lena", "busy", HANDED),
  leave("lena", "idle"),
  leave("lena", "paired"),
  leave("lena", "paired-before"),
  leave("lena", "paired-by-another"),
  leave("lena", "paired-running", HANDED),
  leave("lena", "with-teams", { here: "with-teams" }),

  // Where they are next.
  leave("yan", "yans-visit", { here: "yans-visit" }),
  leave("greg", "third", { here: "third" }),
  leave("greg", "first", { here: "first" }),
  leave("gus", "first", { here: "only" }),
  leave("gus", "only", { here: "only" }),
  { call: "spaces/list", as: "mia" },
  { call: "spaces/list", as: "lena" },
];
