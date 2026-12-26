// Slack workspaces that members add their bots to, where the server has a Slack app for that.
import { createHash } from "node:crypto";
import { askedOf } from "../../chat-apps.mjs";
import { within } from "../../integrations.mjs";
import { ago, NOW } from "../../world.mjs";

export const settings = {
  SLACK_CLIENT_ID: " 12345.67890 ",
  SLACK_CLIENT_SECRET: "a secret & more",
  SLACK_SIGNING_SECRET: "signing",
  SLACK_BOT_TOKEN: "xoxb-of-all",
};

const digest = (text) => createHash("sha256").update(text).digest("hex");
/** What a member comes back with for a beginning that lies in the database already. */
const begun = (world, name) => `${world.tag}${name}`.padEnd(43, "_");

export async function seed(world) {
  await world.person("dan");
  await world.insert("member", {
    ...{ id: world.id("org-dan"), organizationId: world.id("org"), userId: world.id("dan") },
    ...{ role: "member", createdAt: ago(1) },
  });
  await world.session("dan", "dan", "org");
  for (const name of ["b", "a", "c"]) await world.bot(`own-${name}`, "ann");
  await world.bot("own-archived", "ann", "home", { archivedAt: ago(1) });
  await world.bot("own-away", "ann", "away");
  await world.bot("own-paused", "ann", "paused");
  await world.bot("bobs", "bob");
  await world.bot("bobs-2", "bob");
  await world.bot("cats", "cat", "away");
  await world.owner.query('UPDATE "spaces" SET "name" = $1 WHERE "id" = $2', [
    "Älteste",
    world.id("away"),
  ]);

  let placed = 0;
  const workspace = (name, person, bot, space = "home", extra = {}) =>
    world.insert("messaging_installations", {
      ...{ id: world.id(name), provider: "slack", workspaceId: world.id(`team-${name}`) },
      ...{ workspaceName: `Workspace ${name}`, ciphertext: "nothing", updatedAt: ago(1) },
      ...{ spaceId: world.id(space), userId: world.id(person), botId: world.id(bot) },
      ...{ createdAt: new Date(ago(2).getTime() + placed++), ...extra },
    });
  await workspace("first", "ann", "own-a");
  await workspace("away", "ann", "own-away", "away");
  await workspace("bobs", "bob", "bobs");
  await workspace("left", "bob", "own-away", "away");
  await workspace("cats", "cat", "cats", "away");
  await workspace("taken", "ann", "own-b", "home", { ownerAddress: "team:U0" });
  await workspace("line", "ann", "own-b", "home", { provider: "linq" });
  const channel = async (name, installation, bot, extra = {}) => {
    const id = world.id(`channel-${name}`);
    await world.insert("external_conversations", {
      ...{ id, provider: "slack", workspaceId: world.id(`team-${installation}`) },
      ...{ externalKey: `${world.id(installation)}:C${name}`, conversationId: name },
      ...{ participantNames: [], automatedSenderPolicies: {}, updatedAt: ago(1) },
      ...{ spaceId: world.id("home"), botId: world.id(bot), userId: world.id("ann"), ...extra },
    });
  };
  await channel("one", "first", "own-a", { teamChatRules: "Be kind" });
  await channel("two", "first", "own-a");
  await channel("three", "first", "own-b");
  await channel("four", "taken", "own-b");
  await channel("five", "first", "own-a", { externalKey: `${world.id("firsT")}:C5` });
  await channel("six", "first", "own-a", { provider: "teams" });
  const identity = (name, person, bot, installation) =>
    world.insert("messaging_identities", {
      ...{ id: world.id(name), provider: "slack", address: world.id(`address-${name}`) },
      ...{ userId: world.id(person), botId: world.id(bot), spaceId: world.id("home") },
      ...{ createdAt: ago(1), updatedAt: ago(1), verifiedAt: ago(1) },
      installationId: world.id(installation),
    });
  await identity("dans", "dan", "own-a", "first");
  await identity("anns", "ann", "own-b", "taken");
  const session = (name, person, bot, extra = {}) =>
    world.insert("messaging_install_sessions", {
      ...{ id: digest(begun(world, name)), provider: "slack", spaceId: world.id("home") },
      ...{ userId: world.id(person), botId: world.id(bot) },
      ...{ expiresAt: new Date(NOW + 600_000), ...extra },
    });
  await session("over", "ann", "own-a", { expiresAt: ago(0.001) });
  await session("archived", "ann", "own-archived");
  await session("elsewhere", "ann", "own-a", { spaceId: world.id("away") });
  await session("others", "ann", "bobs");
  await session("teams", "ann", "own-a", { provider: "teams" });
  await session("bobs-over", "bob", "bobs", { expiresAt: ago(1) });
}

const call = (name, input, { as = "ann", label = "", ...more } = {}) => ({
  call: `messaging/${name}`,
  name: [name, as, label || (typeof input === "function" ? "" : JSON.stringify(input))].join(" "),
  as,
  ...(input && { input }),
  ...more,
});
const list = (extra) => call("installations/list", undefined, extra);
const status = (extra) => call("status", { includeLinkableBots: true }, extra);
const start = (bot, extra) =>
  call("installations/start", (world) => (bot ? { botId: world.id(bot) } : {}), {
    ...{ label: `with ${bot}`, drawn: /(?<=[?&]state=)[^"]+/g, ...extra },
    save(world, answer) {
      world.state = new URL(answer.authorizationUrl ?? answer.url ?? "x:").searchParams.get(
        "state",
      );
    },
  });
const complete = (word, extra = {}) =>
  call(
    "installations/complete",
    (world) => ({
      state: extra.state?.(world) ?? world.state,
      code: extra.code?.(world) ?? `${world.id(extra.team ?? `team-${word}`)}-${word}`,
    }),
    { label: `${word} ${extra.team ?? ""}`, ...extra },
  );
/** Prisma and Node's crypto have words of their own for what is no text. */
const WORDLESS = /(?<="error":").*(?=","level":"error")/g;
/** From the beginning to the end. */
const adds = (word, bot = "own-a", extra = {}) => [
  start(bot, { as: extra.as }),
  complete(word, extra),
];
const about = (name, ids, extra) =>
  call(
    `installations/${name}`,
    (world) => Object.fromEntries(Object.entries(ids).map(([key, id]) => [key, world.id(id)])),
    { label: JSON.stringify(ids), ...extra },
  );
const move = (id, bot, extra) => about("setBot", { id, botId: bot }, extra);

const WORDS = [
  ...["allows", "renames", "nameless", "blankly", "ownerless", "owned", "odd"],
  ...["over", "used", "overly", "unsaid", "refused", "overdown", "enterprise", "rarely"],
  ...["smaller", "renewing", "lasting", "teamless", "unnamed", "tokenless", "yes"],
  ...["moved", "html", "blank", "gone", "huge", "cut", "list", "null", "text", "down", "created"],
  "marked",
];

export const steps = [
  ...["ann", "bob", "dan", "cat"].map((as) => list({ as })),
  list({ headers: within("away") }),
  ...["ann", "bob", "dan", "cat"].map((as) => status({ as })),
  status({ headers: within("away") }),
  ...["own-a", undefined, "own-away", "own-paused", "own-archived", "bobs", "missing"].map((bot) =>
    start(bot),
  ),
  start(undefined, { headers: within("away") }),
  start(undefined, { as: "bob" }),
  start(undefined, { as: "dan" }),
  start("own-a", { as: "dan" }),

  ...WORDS.flatMap((word) => adds(word)),
  list({ label: "after all" }),
  complete("allows", { label: "a second time" }),
  start("own-a"),
  complete("allows", { as: "bob", label: "what another began" }),
  complete("allows", { team: "team-late", label: "after another tried" }),
  start("own-a"),
  complete("allows", { code: () => "", label: "without a code" }),
  complete("allows", { state: () => "short", label: "with a short state" }),
  complete("allows", { state: () => "!".repeat(43), label: "with a strange state" }),
  complete("allows", { state: () => "a".repeat(43), label: "with an unknown state" }),
  ...["over", "archived", "elsewhere", "others", "teams"].map((name) =>
    complete("allows", { state: (world) => begun(world, name), label: `begun: ${name}` }),
  ),

  // Workspaces that are connected already.
  ...adds("renames", "own-c", { team: "team-first" }),
  ...adds("allows", "own-c", { team: "team-first" }),
  ...adds("allows", "own-away", { team: "team-first" }),
  ...adds("ownerless", "own-b", { team: "team-taken" }),
  ...adds("allows", "own-a", { team: "team-bobs" }),
  ...adds("allows", "bobs", { team: "team-first", as: "bob" }),
  ...adds("renames", "bobs-2", { team: "team-bobs", as: "bob" }),
  ...adds("allows", "own-a", { team: "team-line" }),
  list({ label: "once more" }),
  list({ as: "bob", label: "once more" }),

  move("first", "own-a"),
  move("first", "own-a", { label: "again" }),
  move("first", "own-archived"),
  move("first", "own-away"),
  move("first", "bobs"),
  move("first", "missing"),
  move("bobs", "own-a"),
  move("missing", "own-a"),
  move("left", "bobs", { as: "bob" }),
  move("away", "own-away"),
  move("line", "own-a"),
  about("remove", { id: "first" }),
  about("remove", { id: "first" }, { label: "again" }),
  about("remove", { id: "bobs" }),
  about("remove", { id: "line" }),
  about("remove", { id: "left" }, { as: "bob" }),
  about("remove", { id: "missing" }),
  call("installations/remove", { id: "" }),
  list({ label: "at the end" }),
  list({ as: "dan", label: "at the end" }),
  status({ label: "at the end" }),
  status({ as: "bob", label: "at the end" }),

  // The workspaces' app is nobody's to connect for everyone.
  call("deployment/list"),
  call("link/start", (world) => ({ botId: world.id("own-a") }), {
    drawn: /(?<="code":")[A-Z2-9]{4}-[A-Z2-9]{4}|(?<="expiresAt":")[^"]+/g,
  }),
  // These come last, as Prisma names the new id in its words.
  ...["numbered", "tokens"].flatMap((word) => adds(word, "own-a", { drawn: WORDLESS })),
];

const row = (table, more = "") =>
  `SELECT to_jsonb(made)${more} AS row FROM "${table}" AS made WHERE "userId" LIKE $1`;
export const queries = {
  workspaces: row("messaging_installations"),
  begun: row(
    "messaging_install_sessions",
    ` - 'id' - 'expiresAt' || jsonb_build_object('left', round(extract(epoch FROM "expiresAt" - now()) / 600))`,
  ),
  channels: row("external_conversations"),
  identities: row("messaging_identities"),
};
export const requests = askedOf;
