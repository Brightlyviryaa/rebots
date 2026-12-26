// The accounts, group chats and other people's bots that a member's bots are reached by, and the
// lines that members connect themselves.
import { within } from "../../integrations.mjs";
import { ago } from "../../world.mjs";
import { stored } from "../vault.mjs";

const SECRET = Buffer.from("a secret of thirty-two characters").toString("base64");
const line = (world, number) => stored(JSON.stringify(number), world.id(number.id));

const people = ["dan", "eve", "chief", "unclear", "spaced"];
const hidden = { conversationMode: "private" };
const chosen = { ...hidden, access: "selected" };

export async function seed(world) {
  for (const person of people) await world.person(person);
  const named = (person, name) =>
    world.owner.query('UPDATE "user" SET "name" = $1 WHERE "id" = $2', [name, world.id(person)]);
  await named("unclear", "9f8e7d6c5b4a39281706f5e4d3c2b1a0");
  await named("spaced", "  Mia\u00a0Marie  Moe ");
  // Whoever joins the organization joins its first Space.
  for (const person of people)
    await world.insert("member", {
      ...{ id: world.id(`org-${person}`), organizationId: world.id("org") },
      ...{ userId: world.id(person), role: "member", createdAt: ago(1) },
    });
  await world.owner.query(
    `UPDATE "space_members" SET "role" = 'owner' WHERE "spaceId" = $1 AND "userId" = $2`,
    [world.id("home"), world.id("dan")],
  );
  for (const person of ["dan", "eve", "chief"]) await world.session(person, person, "org");

  const bot = (name, person, extra = {}, space = "home") => world.bot(name, person, space, extra);
  for (const name of ["own-a", "own-b", "own-c", "own-d", "own-e", "own-f"]) await bot(name, "ann");
  await bot("own-private", "ann", hidden);
  await bot("own-archived", "ann", { archivedAt: ago(1) });
  await bot("own-away", "ann", {}, "away");
  await bot("own-away-2", "ann", {}, "away");
  await bot("own-paused", "ann", {}, "paused");
  await bot("bobs-shared", "bob");
  await bot("bobs-private", "bob", hidden);
  await bot("bobs-private-2", "bob", hidden);
  await bot("bobs-selected", "bob", chosen);
  await bot("bobs-member", "bob", chosen);
  await bot("bobs-lost", "bob", chosen);
  await bot("cats-private", "cat", hidden, "away");
  await bot("cats-hidden", "cat", hidden, "private");
  await bot("cats-own", "cat", {}, "private");
  await bot("eves", "eve");
  await bot("unclears", "unclear");
  await bot("spaceds", "spaced");
  await world.insert("bot_members", {
    ...{ spaceId: world.id("home"), botId: world.id("bobs-member"), userId: world.id("ann") },
    role: "user",
  });

  const installation = (name, person, of, extra = {}, space = "home") =>
    world.insert("messaging_installations", {
      ...{ id: world.id(name), provider: "slack", workspaceId: world.id(name) },
      ...{ workspaceName: `Workspace ${name}`, ciphertext: "nothing", updatedAt: ago(1) },
      ...{ spaceId: world.id(space), userId: world.id(person), botId: world.id(of), ...extra },
    });
  await installation("slack-bob", "bob", "bobs-shared");
  await installation("slack-cat", "cat", "cats-private", {}, "away");
  let linked = 0;
  const identity = (name, person, of, provider, extra = {}, space = "home") =>
    world.insert("messaging_identities", {
      ...{ id: world.id(name), provider, address: world.id(`address-${name}`) },
      ...{ userId: world.id(person), botId: world.id(of), spaceId: world.id(space) },
      ...{ createdAt: new Date(ago(2).getTime() + linked++), updatedAt: ago(1), ...extra },
      verifiedAt: ago(1),
    });
  await identity("telegram", "ann", "own-a", "telegram", { displayName: "Ann \u202eT" });
  await identity("slack", "ann", "bobs-private", "slack", {
    ...{ installationId: world.id("slack-bob"), displayName: "" },
  });
  await identity("answers", "ann", "own-b", "linq-whatsapp");
  await identity("lost", "ann", "bobs-lost", "whatsapp");
  await identity("archived", "ann", "own-archived", "sendblue");
  await identity("away", "ann", "own-away", "linq", {}, "away");
  await identity("away-slack", "ann", "cats-private", "slack", {
    ...{ installationId: world.id("slack-cat") },
    ...{ spaceId: world.id("away") },
  });
  await identity("bobs", "bob", "bobs-shared", "telegram");
  await identity("bobs-own-private", "bob", "bobs-private-2", "lark");
  await identity("dans", "dan", "bobs-selected", "teams");
  await identity("unclears", "unclear", "unclears", "telegram");
  await identity("spaceds", "spaced", "spaceds", "telegram");

  const channel = async (name, extra = {}) =>
    world.insert("messaging_channels", {
      ...{ id: world.id(name), threadId: world.id(`thread-${name}`), provider: "telegram" },
      ...{ updatedAt: ago(1), ...extra },
    });
  await channel("group", { name: "The \u202egroup" });
  await channel("nameless", { provider: "linq" });
  let joined = 0;
  const membership = (name, of, status, by) =>
    world.insert("messaging_channel_members", {
      ...{ id: world.id(name), channelId: world.id(of), status },
      ...{ address: world.id(`address-${name}`), identityId: by && world.id(by) },
      updatedAt: new Date(ago(1).getTime() - 1000 * joined++),
    });
  await membership("invited", "group", "invited", "telegram");
  await membership("invited-2", "nameless", "invited", "answers");
  await membership("approved", "group", "approved", "slack");
  await membership("declined", "group", "declined", "away");
  await membership("left", "nameless", "left", "telegram");
  await membership("bobs-invited", "group", "invited", "bobs");
  await membership("unknown", "nameless", "approved");

  let connected = 0;
  const connection = (name, from, to, status) =>
    world.insert("agent_connections", {
      ...{ id: world.id(name), requesterBotId: world.id(from), targetBotId: world.id(to), status },
      updatedAt: new Date(ago(1).getTime() - 1000 * connected++),
    });
  await connection("asked", "bobs-shared", "own-a", "pending");
  await connection("asked-2", "unclears", "own-a", "pending");
  await connection("asked-3", "spaceds", "own-b", "approved");
  await connection("asks", "own-a", "unclears", "pending");
  await connection("asks-2", "own-a", "spaceds", "approved");
  await connection("asks-3", "own-b", "bobs-shared", "declined");
  await connection("asks-4", "own-b", "eves", "revoked");
  await connection("asks-private", "own-away", "bobs-private-2", "approved");
  await connection("asks-unlinked", "own-a", "eves", "approved");
  await connection("asks-missing", "own-a", "missing", "approved");
  await connection("asks-own", "own-a", "own-b", "pending");
  await connection("asked-by-private", "bobs-private", "own-b", "pending");
  await connection("not-linked", "bobs-shared", "own-c", "pending");
  await connection("of-others", "bobs-shared", "unclears", "pending");
  await connection("to-linked", "bobs-shared", "bobs-private", "pending");
  const invitation = (from, to, status, extra = {}) =>
    world.insert("messaging_outbound", {
      ...{ id: world.id(`${from}-${to}`), kind: "dm", body: "Hello", provider: "telegram" },
      idempotencyKey: `connect:${world.id(from)}:${world.id(to)}`,
      ...{ status, updatedAt: ago(1), ...extra },
    });
  await invitation("own-a", "unclears", "pending");
  await invitation("own-a", "spaceds", "sent", { providerHandle: "handle" });
  await invitation("own-b", "bobs-shared", "retry");
  await invitation("own-b", "eves", "sent");
  await invitation("own-a", "eves", "failed");
  await invitation("bobs-shared", "own-a", "sending");

  const number = { apiKey: "key", phoneNumber: "+15550100", enabled: true };
  const whatsapp = { ...number, provider: "linq-whatsapp", signingSecret: SECRET };
  const own = (name, person, of, provider, sealed, extra = {}, space = "home") =>
    installation(
      ...[name, person, of],
      ...[{ provider, workspaceName: "+15550100", ciphertext: sealed, ...extra }, space],
    );
  const texts = { ...number, provider: "linq", signingSecret: "secret" };
  await own("line-a", "ann", "own-c", "linq", line(world, { id: "line-a", ...texts }));
  const eea = { ...whatsapp, allowedMarkets: ["EEA"] };
  await own("line-b", "ann", "own-d", "linq-whatsapp", line(world, { id: "line-b", ...eea }), {
    createdAt: ago(3),
  });
  const wrong = { ...whatsapp, allowedMarkets: ["US"] };
  await own("line-c", "ann", "own-e", "linq-whatsapp", line(world, { id: "line-c", ...wrong }));
  await own("line-d", "ann", "own-f", "linq-whatsapp", "nothing");
  await own("line-e", "ann", "own-f", "linq-whatsapp", stored("{", world.id("line-e")));
  await own("line-f", "ann", "own-f", "linq-whatsapp", stored("[]", world.id("line-f")));
  await own("line-g", "ann", "own-paused", "linq", "nothing", {}, "paused");
  await own("line-bob", "bob", "bobs-shared", "linq", line(world, { id: "line-bob", ...texts }));
  const start = Buffer.from(world.tag).toString("hex");
  world.fixed = (name) => start + name.padStart(32 - start.length, "0");
  await own(...["fixed", "ann", "own-a", "linq", "nothing"], {
    id: world.fixed("000000000001"),
    workspaceId: world.fixed("000000000001"),
  });
  await identity("of-line", "eve", "own-e", "linq", { installationId: world.id("line-c") });
  await identity("of-fixed", "ann", "own-e", "linq", {
    ...{ installationId: world.fixed("000000000001") },
  });
}

const call = (name, input, { as = "ann", label = "", ...more } = {}) => ({
  call: `messaging/${name}`,
  name: [name, as, typeof input === "function" ? "" : JSON.stringify(input), label].join(" "),
  as,
  ...(input && { input }),
  ...more,
});
/** Asks with the ids of these rows. */
const about = (name, ids, more = {}, extra = {}) =>
  call(
    name,
    (world) => ({
      ...Object.fromEntries(Object.entries(ids).map(([key, id]) => [key, world.id(id)])),
      ...more,
    }),
    { label: JSON.stringify({ ...ids, ...more }), ...extra },
  );
const status = (extra) => call("status", undefined, extra);
const bots = (extra) => call("status", { includeLinkableBots: true }, extra);

const link = (of, as = "ann") =>
  about(
    "link/start",
    { botId: of },
    {},
    {
      as,
      drawn: /(?<="code":")[A-Z2-9]{4}-[A-Z2-9]{4}|(?<="expiresAt":")[^"]+/g,
      save(_, { code, expiresAt }) {
        const left = code ? Date.parse(expiresAt) - Date.now() : 600_000;
        if (left < 480_000 || left > 660_000) throw new Error(`the code lasts ${left} ms`);
      },
    },
  );
const move = (identity, to, extra) =>
  about("identities/setBot", { identityId: identity, botId: to }, {}, extra);

const TEXTS = { apiKey: " key ", signingSecret: "secret", phoneNumber: "+1 (555) 010-0200" };
const number = (more, of = "own-a", extra = {}) =>
  about("personal/save", { botId: of }, { provider: "linq", ...TEXTS, ...more }, extra);
const whatsapp = (more, of, extra) =>
  number({ provider: "linq-whatsapp", signingSecret: `whsec_${SECRET}`, ...more }, of, extra);
const again = (fixed, more, of = "own-a", extra = {}) =>
  call(
    "personal/save",
    (world) => ({
      ...{ id: world.fixed(fixed), botId: world.id(of), provider: "linq", ...TEXTS, ...more },
    }),
    { label: `${fixed} ${of} ${JSON.stringify(more)}`, ...extra },
  );

export const steps = [
  status(),
  status({ as: "bob" }),
  status({ as: "eve" }),
  status({ as: "chief" }),
  status({ as: "cat" }),
  status({ as: "gone", native: false }),
  status({ headers: within("away") }),
  bots(),
  bots({ as: "bob" }),
  bots({ as: "dan" }),
  bots({ as: "eve" }),
  bots({ as: "cat" }),
  bots({ headers: within("away") }),
  call("status", { includeLinkableBots: false }),
  call("status", { includeLinkableBots: "yes" }),
  call("status", {}),

  ...["own-private", "own-c", "own-a", "own-b", "own-archived", "own-away-2", "own-paused"].map(
    (of) => link(of),
  ),
  ...["bobs-shared", "bobs-private", "bobs-private-2", "bobs-selected", "bobs-member"].map((of) =>
    link(of),
  ),
  ...["cats-hidden", "cats-private", "missing", "eves"].map((of) => link(of)),
  ...["bobs-private", "bobs-private-2", "bobs-shared", "own-c"].map((of) => link(of, "bob")),
  ...["bobs-selected", "bobs-member", "own-private", "own-c"].map((of) => link(of, "dan")),
  link("cats-own", "cat"),
  link("own-c", "eve"),
  call("link/start", { botId: "" }),
  call("link/start", {}),

  move("telegram", "own-c"),
  status({ label: "after a move" }),
  move("telegram", "own-c", { label: "again" }),
  move("telegram", "own-b"),
  move("telegram", "own-archived"),
  move("telegram", "bobs-shared"),
  move("telegram", "bobs-member"),
  move("telegram", "bobs-selected"),
  move("telegram", "own-away-2"),
  move("telegram", "missing"),
  move("missing", "own-a"),
  move("bobs", "own-a"),
  move("telegram", "own-away-2", { headers: within("away") }),
  move("slack", "own-away-2", { headers: within("away") }),
  move("slack", "own-d"),
  move("away-slack", "own-e"),
  move("lost", "bobs-lost"),
  move("telegram", "own-a"),
  move("bobs", "own-a", { as: "bob" }),
  status({ label: "after all moves" }),
  about("identities/unlink", { identityId: "archived" }),
  about("identities/unlink", { identityId: "archived" }, {}, { label: "again" }),
  about("identities/unlink", { identityId: "bobs" }),

  call("channels/list"),
  call("channels/list", undefined, { as: "bob" }),
  call("channels/list", undefined, { as: "eve" }),
  ...["approved", "declined", "left", "bobs-invited", "unknown", "missing"].flatMap((id) =>
    [true, false].map((accept) => about("channels/respond", { membershipId: id }, { accept })),
  ),
  about("channels/respond", { membershipId: "invited" }, { accept: true }),
  about("channels/respond", { membershipId: "invited" }, { accept: false }),
  about("channels/respond", { membershipId: "invited-2" }, { accept: false }),
  about("channels/respond", { membershipId: "invited-2" }, { accept: "yes" }),
  about("channels/respond", { membershipId: "invited" }, { accept: true }, { as: "eve" }),
  call("channels/list", undefined, { label: "after the answers", drawn: /$^/ }),
  ...["bobs-invited", "missing", "invited", "invited", "left", "declined"].map((id, at) =>
    about("channels/leave", { membershipId: id }, {}, { label: `${id} ${at}` }),
  ),
  about("channels/leave", { membershipId: "invited" }, {}, { as: "eve" }),
  call("channels/list", undefined, { label: "at the end", as: "bob" }),

  call("connections/list"),
  call("connections/list", undefined, { as: "bob" }),
  call("connections/list", undefined, { as: "eve" }),
  call("connections/list", undefined, { as: "dan" }),
  ...["asked-3", "asks", "not-linked", "of-others", "missing"].map((id) =>
    about("connections/respond", { connectionId: id }, { accept: false }),
  ),
  about("connections/respond", { connectionId: "asked-2" }, { accept: false }),
  about("connections/respond", { connectionId: "asked-2" }, { accept: false }, { label: "again" }),
  about("connections/respond", { connectionId: "asks-own" }, { accept: false }),
  about("connections/respond", { connectionId: "asked-by-private" }, { accept: false }),
  about("connections/respond", { connectionId: "asked" }, { accept: false }, { as: "eve" }),
  about("connections/respond", { connectionId: "asked" }, { accept: true }, { native: false }),
  about(
    ...["connections/respond", { connectionId: "missing" }, { accept: true }],
    ...[{ native: false }],
  ),
  ...["asked", "asks", "asks-2", "asks-3", "asks-4", "asks-unlinked", "not-linked"].map((id) =>
    about("connections/revoke", { connectionId: id }),
  ),
  about("connections/revoke", { connectionId: "asks" }, {}, { label: "again" }),
  about("connections/revoke", { connectionId: "of-others" }),
  about("connections/revoke", { connectionId: "missing" }),
  about("connections/revoke", { connectionId: "asks-private" }, {}, { as: "bob" }),
  about("connections/revoke", { connectionId: "asks-private" }, {}, { as: "eve" }),
  call("connections/list", undefined, { label: "at the end", unordered: true }),

  call("personal/list", undefined, { unorderedLog: true }),
  call("personal/list", undefined, { as: "bob" }),
  call("personal/list", undefined, { as: "eve" }),
  call("personal/prepare", { provider: "linq" }),
  call("personal/prepare", { provider: "linq-whatsapp" }),
  call("personal/prepare", { provider: "whatsapp" }),
  number({}),
  number({ allowedMarkets: "US" }, "own-b"),
  number({ phoneNumber: "555 0100" }),
  number({ phoneNumber: "+0555010" }),
  number({ phoneNumber: "+1555010020030040" }),
  number({ phoneNumber: "+15.55-01(00)" }, "own-away"),
  number({ apiKey: " " }),
  number({ apiKey: "x".repeat(16_385) }),
  ...["bobs-shared", "bobs-private", "own-archived", "own-paused", "missing"].map((of) =>
    number({}, of),
  ),
  whatsapp({}),
  whatsapp({ allowedMarkets: "br, tr\neea" }),
  whatsapp({ allowedMarkets: ["TR", "de", "TR"] }),
  whatsapp({ allowedMarkets: "US" }),
  whatsapp({ allowedMarkets: ["BR", ""] }),
  whatsapp({ allowedMarkets: "" }),
  whatsapp({ allowedMarkets: [] }),
  whatsapp({ allowedMarkets: null }),
  whatsapp({ signingSecret: "not base64!" }),
  whatsapp({ signingSecret: "whsec_" }),
  whatsapp({ signingSecret: "not base64!", phoneNumber: "1", allowedMarkets: "US" }),
  whatsapp({ phoneNumber: "15550100", allowedMarkets: "US" }),
  ...["YQ", "YQ==", "YQ=", "YWI", "YWJj", "YWJjZA", "YWJjZ", "a", "ab-_", "Y=Q"].map((secret) =>
    whatsapp({ signingSecret: secret }),
  ),
  again("000000000001", {}, "own-c"),
  again("000000000001", { phoneNumber: "+15550199" }, "own-away"),
  again("000000000001", {}, "own-away", { as: "bob" }),
  again("000000000001", { provider: "linq-whatsapp", signingSecret: SECRET }),
  again("000000000002", {}),
  again("000000000002", {}, "bobs-shared", { as: "bob" }),
  again("000000000003", { provider: "linq-whatsapp", signingSecret: SECRET }, "own-b"),
  again("000000000003", { provider: "linq-whatsapp", signingSecret: SECRET, allowedMarkets: "BR" }),
  number({ id: "short" }),
  number({ id: "A".repeat(32) }),
  call("personal/list", undefined, { label: "after all", unorderedLog: true }),
  call("personal/list", undefined, { label: "written by the other", crossed: true }),
  ...["line-a", "line-a", "line-bob", "slack-bob", "line-c", "missing"].map((id, at) =>
    about("personal/remove", { id }, {}, { label: `${id} ${at}` }),
  ),
  about("personal/remove", { id: "slack-bob" }, {}, { as: "bob" }),
  call("personal/remove", { id: "" }),

  ...["ann", "bob"].flatMap((as) => [
    call("deployment/list", undefined, { as }),
    call("deployment/save", { provider: "slack", config: {} }, { as }),
    call("deployment/setEnabled", { provider: "slack", enabled: false }, { as }),
    call("deployment/remove", { provider: "slack" }, { as }),
  ]),
  call("installations/list"),
  call("installations/start", {}),
  call("installations/complete", { state: "a", code: "b" }),
  call("installations/remove", { id: "a" }),
  call("installations/setBot", { id: "a", botId: "b" }),
  status({ label: "at the end" }),
];

export const tables = ["messaging_identities"];
export const queries = {
  codes: `SELECT (to_jsonb(made) - 'id' - 'code' - 'expiresAt') || jsonb_build_object('letters', length("code"),
    'lasts', round(extract(epoch FROM "expiresAt" - "createdAt"))) AS row
    FROM "messaging_link_codes" AS made WHERE "userId" LIKE $1`,
  channels: `SELECT to_jsonb(member) AS row FROM "messaging_channel_members" AS member WHERE "id" LIKE $1`,
  connections: `SELECT to_jsonb(link) AS row FROM "agent_connections" AS link WHERE "id" LIKE $1`,
  invitations: `SELECT to_jsonb(sent) AS row FROM "messaging_outbound" AS sent WHERE "id" LIKE $1`,
  lines: `SELECT to_jsonb(line) AS row FROM "messaging_installations" AS line WHERE "userId" LIKE $1`,
};
