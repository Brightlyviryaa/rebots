import { skill } from "../agents.mjs";
import { ago } from "../world.mjs";

const template = (name) => ({
  name,
  summary: "Does things",
  description: "",
  instructions: "Do things.",
  skills: [],
  routines: [{ name: "Daily", prompt: "Look", crons: ["0 9 * * *"] }],
  apps: [],
});

export async function seed(world) {
  await world.person("chief");
  await world.session("chief", "chief", "org");
  await world.insert("member", {
    id: world.id("org-chief"),
    organizationId: world.id("org"),
    userId: world.id("chief"),
    role: "member",
    createdAt: new Date(),
  });
  const bot = (name, person, extra) => world.bot(`shared-${name}`, person, "home", extra);
  await bot("listed", "ann", {});
  await bot("archived", "ann", { archivedAt: new Date() });
  await bot("moved", "ann", {});
  await bot("bob", "bob", {});
  const share = (name, of, extra = {}) =>
    world.insert("bot_template_shares", {
      id: world.id(`share-${name}`),
      templateId: `shared-${world.id(of)}`,
      botId: world.id(`shared-${of}`),
      userId: world.id("ann"),
      template: template(name),
      createdAt: ago(3),
      updatedAt: ago(3),
      ...extra,
    });
  await share("listed", "listed", { status: "approved", version: 4, reviewedAt: ago(2) });
  await share("next", "listed", { createdAt: ago(1) });
  await share("turned", "bob", { status: "rejected", reason: "No", reviewedAt: ago(1) });
  await share("first", "archived", { createdAt: ago(2) });
  await share("moved", "moved", { userId: world.id("bob") });
  await share("odd", "moved", {
    template: { name: 5 },
    // Oldest in both answers, which hold both worlds: the TypeScript API is asked first.
    createdAt: ago(world.tag.startsWith("t") ? 4 : 5),
  });
  await share("up", "archived", { status: "approved", reviewedAt: ago(1) });
  await seedDrafts(world, share);
}

const LONG = "l".repeat(20_001);
/** The bots that are shared, each with what it has besides. */
const DRAFTS = {
  whole: { instructions: "Use @notes, @Garden tools, @odd!name, @broken, @wordy and @Of us." },
  plain: { instructions: "Be kind.", description: "\u202eA bot" },
  forced: { instructions: "Do it." },
  nameless: { name: " ", instructions: "Do it." },
  silent: { instructions: " \n" },
  backwards: { name: "\u202e", instructions: "Do it." },
  mailed: { instructions: "Write to someone@example.com." },
  keyed: { instructions: `Use sk-ant-${"a1B2c3D4e5".repeat(3)}` },
  homed: { instructions: "Look in /home/someone/files" },
  secretive: { instructions: "Use @leaky." },
  resting: { instructions: "Rest.", archivedAt: new Date() },
  "listed-anew": { instructions: "Second." },
  handed: { instructions: "Mine now." },
};
const ROUTINES = [
  ["whole", "Weekly", { prompt: "Say @third first", crons: ["0 9 * * 1"] }],
  ["whole", "Hooked", { prompt: "@never", webhookEnabled: true }],
  ["whole", "On GitHub", { githubEnabled: true }],
  ["whole", "Told", { messageProvider: "slack" }],
  ["whole", "Mailed", { emailSenders: "owner" }],
  ["whole", "Own", { memberUserId: "bob" }],
  ["whole", "Of bob", { userId: "bob" }],
  ["whole", "Ends", { endsAt: new Date(Date.UTC(2090, 1, 1)) }],
  ["whole", "Once", { crons: ["0 9 1 1 *"] }],
  ["whole", "Wrong", { crons: ["0 9 * * 1", "every day"] }],
  ["whole", "Without a time", { crons: [] }],
  ["whole", "", { prompt: "nameless" }],
  ["whole", "Too long", { prompt: "p".repeat(4_001) }],
  ["forced", "A", { prompt: "/notes now, and @third" }],
  ["forced", "B", { prompt: "/nothing @third" }],
  ...["C", "D", "E", "F"].map((name) => ["forced", name, { prompt: `${name} @fourth` }]),
];
const SKILLS = [
  ["notes", { more: "allowed-tools: x\n" }],
  ["Garden", {}],
  ["Garden tools", {}],
  ["odd!name", {}],
  ["broken", { content: "no front matter" }],
  ["wordy", { body: LONG }],
  ["leaky", { body: `Use sk-ant-${"a1B2c3D4e5".repeat(3)}` }],
  ["third", {}],
  ["fourth", {}],
  ["Of us", { spaceId: null, userId: null, organizationId: "org" }],
  ["never", {}],
  ["of the server", { source: "plugin" }],
];

async function seedDrafts(world, share) {
  for (const [name, extra] of Object.entries(DRAFTS))
    await world.bot(`shared-${name}`, "ann", "home", extra);
  for (const [index, [bot, name, extra]] of ROUTINES.entries()) {
    const people = Object.entries(extra).map(([column, value]) => [
      column,
      /userId$/i.test(column) ? world.id(value) : value,
    ]);
    await world.insert("routines", {
      ...{ id: world.id(`routine-${index}`), name, prompt: "Look", crons: ["0 9 * * *"] },
      ...{ botId: world.id(`shared-${bot}`), spaceId: world.id("home"), userId: world.id("ann") },
      ...{ timezone: "UTC", createdAt: ago(1 + index / 100), updatedAt: ago(1) },
      ...Object.fromEntries(people),
    });
  }
  for (const [name, { more, body = `Do ${name}.`, organizationId, ...extra }] of SKILLS)
    await world.insert("agent_skills", {
      ...{ id: world.id(`skill-${name}`), name, description: "Does", source: "user" },
      ...{ spaceId: world.id("home"), userId: world.id("ann"), updatedAt: ago(1) },
      content: skill(name, `Does ${name}`, body, more),
      ...extra,
      ...(organizationId && { organizationId: world.id(organizationId) }),
    });
  // Listed before, and turned down since.
  await share("listed-anew", "listed-anew", {
    ...{ status: "approved", version: 2, reviewedAt: ago(2) },
    template: { ...template("Shared"), routines: [], skills: [] },
  });
  await share("turned-anew", "listed-anew", { status: "rejected", reviewedAt: ago(1) });
  await share("of bob", "handed", { userId: world.id("bob"), createdAt: ago(1) });
  await share("still bob's", "handed", {
    ...{ userId: world.id("bob"), status: "approved", version: 1, reviewedAt: ago(3) },
    template: PACKED,
  });
}

/** A listed template with skills that whoever takes it may have. */
const PACKED = {
  ...template("Packed"),
  instructions: "Use @notes and @garden tools, or @Garden.",
  skills: ["notes", "Garden tools", "Garden", "fresh"].map((name) => ({
    ...{ name, description: `Does ${name}`, body: `Do ${name}.` },
  })),
  routines: [
    { name: "Daily", prompt: "/notes then @garden tools and @fresh", crons: ["0 9 * * *"] },
    { name: "Often", prompt: "Look", crons: ["0 9 * * *", "0 18 * * *"] },
  ],
};

const shares = (as, status) => ({
  call: "bots/templateShares",
  as,
  name: `templateShares ${as} ${status}`,
  input: { status },
});
const review = (as, name, decision, reason) => ({
  call: "bots/reviewTemplateShare",
  as,
  name: `reviewTemplateShare ${as} ${name} ${decision}`,
  input: (world) => ({ id: world.id(`share-${name}`), decision, reason }),
});
const unshare = (as, bot) => ({
  call: "bots/unshareTemplate",
  as,
  name: `unshareTemplate ${as} ${bot}`,
  input: (world) => ({ botId: world.id(`shared-${bot}`) }),
});

/** What a bot would share is named the same by both, which no answer shows. */
const names = new Map();
const sharing = (as, bot) => ({
  call: "bots/templateSharing",
  as,
  name: `templateSharing ${as} ${bot}`,
  input: (world) => ({ botId: world.id(`shared-${bot}`) }),
  save: (world, { fingerprint }) => {
    if (!fingerprint) return;
    world.saved[bot] = fingerprint;
    world.named = (world.named ?? 0) + 1;
    const other = names.get(world.named) ?? fingerprint;
    if (other !== fingerprint) throw new Error(`${bot} has another fingerprint on each side`);
    names.set(world.named, fingerprint);
  },
});
const send = (as, bot, summary = "It helps", extra = {}) => ({
  call: "bots/shareTemplate",
  as,
  name: `shareTemplate ${as} ${bot} ${JSON.stringify(summary).slice(0, 60)}`,
  input: (world) => ({
    botId: world.id(`shared-${bot}`),
    fingerprint: world.saved[bot] ?? "none",
    summary,
  }),
  ...extra,
});
const change = (bot, set) => (world) =>
  world.owner.query(`UPDATE "bots" SET ${set} WHERE "id" = $1`, [world.id(`shared-${bot}`)]);
const lists = (as, extra = {}) => ({
  ...{ call: "bots/templates", as, name: `templates ${as}`, serverWide: true },
  ...{ unordered: true, ...extra },
});
/** Makes a bot of a template, `shared` ones being those of this world. */
const from = (as, name, version, { shared, title = "", ...extra } = {}) => ({
  call: "bots/createFromTemplate",
  as,
  name: `createFromTemplate ${as} ${name} ${version} ${title}`,
  input: (world) => ({
    templateId: shared ? `shared-${world.id(name)}` : name,
    version,
    ...extra.more,
  }),
  drawn: /(?<="color":")#[0-9A-F]{6}(?=")/g,
  ...extra,
});
const BUILT_IN = ["morning-briefing", "inbox-triage", "pr-reviewer", "topic-watch"];
const rest = (key) => (world) =>
  world.owner.query(
    `UPDATE "bots" SET "archivedAt" = now() WHERE "id" IN
      (SELECT "botId" FROM "agent_imports" WHERE "importKey" = $1 AND "userId" = $2)`,
    [`template:${key(world)}`, world.id("bob")],
  );
const ofHanded = (world) => `shared-${world.id("handed")}`;
const policy = (columns) => async (world) => {
  await world.owner.query(`DELETE FROM "space_policies" WHERE "spaceId" = $1`, [world.id("home")]);
  if (columns)
    await world.insert("space_policies", {
      ...{ spaceId: world.id("home"), updatedAt: ago(1), ...columns },
    });
};
const creations = [
  lists("ann"),
  lists("bob"),
  ...BUILT_IN.map((id) => from("bob", id, 1)),
  from("bob", "topic-watch", 1, { title: "again" }),
  from("bob", "topic-watch", 7, { title: "of another version", more: { name: "Else" } }),
  from("ann", "topic-watch", 7),
  from("ann", "topic-watch", 1, { more: { name: " Watcher " } }),
  from("cat", "topic-watch", 1, { more: { name: " " } }),
  from("ann", "nothing", 1),
  from("ann", "shared-nothing", 1),
  from("ann", "Not A Slug", 1),
  // A bot that rests is not the template's any more.
  from("bob", "topic-watch", 1, {
    ...{ title: "after the other rests", before: rest(() => "topic-watch") },
  }),
  lists("bob"),
  // What ann has has the same content; bob has something else of one name.
  from("ann", "handed", 1, { shared: true }),
  from("bob", "handed", 2, { shared: true }),
  from("bob", "handed", 1, {
    shared: true,
    before: (world) =>
      world.insert("agent_skills", {
        ...{ id: world.id("bob's notes"), name: "Notes", description: "Other", source: "user" },
        ...{ spaceId: world.id("home"), userId: world.id("bob"), updatedAt: ago(1) },
        content: skill("Notes", "Other", "Something else."),
      }),
  }),
  // The skills it brought are still there, two of them by other names.
  from("bob", "handed", 1, {
    ...{ shared: true, title: "after the other rests", before: rest(ofHanded) },
  }),
  from("bob", "handed", 1, {
    shared: true,
    title: "after a skill changed",
    before: async (world) => {
      await rest(ofHanded)(world);
      await world.owner.query(
        `UPDATE "agent_skills" SET "content" = "content" || 'x' WHERE "userId" = $1 AND "name" = 'fresh'`,
        [world.id("bob")],
      );
    },
  }),
  from("cat", "handed", 1, { shared: true, before: change("handed", `"archivedAt" = now()`) }),
  from("cat", "handed", 1, {
    ...{ shared: true, title: "again", before: change("handed", `"archivedAt" = NULL`) },
  }),
  lists("bob"),
  from("bob", "pr-reviewer", 1, {
    title: "where members may not",
    before: async (world) => {
      await rest(() => "pr-reviewer")(world);
      await policy({ membersCreateBots: false })(world);
    },
    after: policy(),
  }),
];
const drafts = [
  ...Object.keys(DRAFTS).map((bot) => sharing("ann", bot)),
  sharing("bob", "whole"),
  sharing("cat", "whole"),
  sharing("ann", "none"),
  sharing("bob", "handed"),
  ...Object.keys(DRAFTS).map((bot) => send("ann", bot)),
  ...["plain", "listed-anew"].flatMap((bot) => [
    send("ann", bot, "Another \u202eline"),
    sharing("ann", bot),
  ]),
  send("bob", "plain"),
  send("ann", "none"),
  send("ann", "plain", " "),
  send("ann", "plain", "s".repeat(121)),
  send("ann", "plain", "\u202e"),
  send("ann", "plain", "Mail someone@example.com"),
  send("ann", "plain", "After a change", { before: change("plain", `"description" = 'New'`) }),
  sharing("ann", "plain"),
  send("ann", "plain", "After another look"),
  sharing("ann", "plain"),
  lists("ann"),
];

export const steps = [
  ...creations,
  ...drafts,
  shares("ann", "pending"),
  ...["approved", "rejected", "pending"].map((status) => ({
    ...shares("chief", status),
    serverWide: true,
    unordered: true,
  })),
  review("ann", "next", "approve"),
  review("chief", "next", "approve", "because"),
  review("chief", "next", "approve"),
  review("chief", "next", "approve"),
  review("chief", "next", "reject", " Changed my mind "),
  review("chief", "next", "reject", "Again"),
  review("chief", "first", "approve"),
  review("chief", "up", "approve"),
  review("chief", "moved", "approve"),
  review("chief", "moved", "reject", "Not yours"),
  review("chief", "odd", "reject", "Unreadable"),
  review("chief", "none", "approve"),
  unshare("bob", "listed"),
  unshare("ann", "listed"),
  unshare("ann", "listed"),
  unshare("ann", "archived"),
  unshare("ann", "none"),
  unshare("cat", "listed"),
  unshare("bob", "bob"),
];

export const queries = {
  bot_template_shares: `SELECT to_jsonb(s) - 'createdAt' AS row FROM "bot_template_shares" s
    WHERE "userId" LIKE $1`,
  bots: `SELECT to_jsonb(bot) - 'color' AS row FROM "bots" AS bot WHERE bot."spaceId" LIKE $1`,
  made: `SELECT to_jsonb(made) AS row FROM "agent_imports" AS made WHERE made."spaceId" LIKE $1`,
  messages: `SELECT to_jsonb(said) - 'searchTokens' AS row FROM "messages" AS said
    JOIN "threads" AS chat ON chat."id" = said."threadId" WHERE chat."spaceId" LIKE $1`,
};
export const tables = ["agent_skills", "routines", "threads"];
export const requests = (world) => [world.open("message", "blocks")];
