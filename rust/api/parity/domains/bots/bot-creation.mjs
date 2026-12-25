// Making bots: whom they belong to, what they look like, their computer, chat, memory and tools,
// and the turn in which they greet their maker.
import { createHash } from "node:crypto";
import { workspace } from "../../workspace.mjs";
import { ago } from "../../world.mjs";
import { choice, connect, saved } from "../models/models.mjs";

const { BOT_COLOR_LIST } = await workspace("@rakazo/contracts");
const { avatarIdentitySeed, seededLogoAvatarColor } = await workspace("@rakazo/core");

const PALETTE = BOT_COLOR_LIST.map(({ hex }) => hex);
const PICTURE = "data:image/png;base64,iVBORw0KGgo=";
const FILE = `/api/v1/bot-avatars/space/bot/${"0f".repeat(16)}`;
const MODEL = ["openai", "sk-0", { model: "gpt-5.2" }];
const PEOPLE = {
  owner: { shortReplies: true },
  maker: {},
  silent: {},
  long: { shortReplies: false, botAvatarSet: "matte" },
  odd: { botAvatarSet: "unknown", name: "cmaaaaaaaaaaaaaaaaaaaaaaaa" },
  nameless: { name: " " },
  renter: {},
  full: {},
  guest: {},
};
/** An id someone keeps for a bot, which is another one in each world. */
const kept = (world, name) =>
  `c${createHash("sha256").update(world.id(name)).digest("hex").slice(0, 24)}`;

export async function seed(world) {
  for (const [person, extra] of Object.entries(PEOPLE)) await world.person(person, extra);
  const members = Object.keys(PEOPLE).filter((person) => person !== "guest");
  await world.organization("firm", {
    ...Object.fromEntries(members.map((person) => [person, "member"])),
    ...{ owner: "owner", guest: "guest" },
  });
  const space = (name, people, extra) => world.space(name, "firm", people, extra);
  const by = (person) => ({ createdByUserId: world.id(person) });
  await space("first", ["owner", "maker", "silent"], { isDefault: true, ...by("owner") });
  await space("work", members, { name: "  The work  ", ...by("owner") });
  await space("colors", ["owner", "maker"]);
  await space("ownerless", ["maker", "renter", "full"], { name: " " });
  await space("locked", ["owner", "maker"]);
  await space("modelled", ["owner"]);
  await space("leaving", ["owner"], { deletingAt: ago(1) });
  await space("resting", ["owner"], { pausedAt: ago(1) });
  await world.owner.query(
    `UPDATE "space_members" SET "role" = 'owner' WHERE "userId" = $1 AND "spaceId" LIKE $2`,
    [world.id("owner"), `${world.tag}%`],
  );
  await world.session("guest", "guest", "firm");
  for (const person of members) {
    await world.session(person, person, "firm");
    if (person === "silent") continue;
    await connect(world, person, MODEL, 0);
    await choice(world, person, { provider: "openai", modelId: "gpt-5.2", credentialId: 0 });
  }
  for (const [name, extra] of [
    ["locked", { membersCreateBots: false }],
    ["modelled", { modelProvider: "openai", modelId: "gpt-5.2" }],
  ])
    await world.insert("space_policies", { spaceId: world.id(name), updatedAt: ago(1), ...extra });
  for (const [person, extra] of [
    ["owner", { use: "both", teamSize: " 5–10 ", reason: `  Sort "mail" 😀${"x".repeat(400)} ` }],
    ["maker", { use: "work", reason: "Secret" }],
  ])
    await world.insert("signup_surveys", { userId: world.id(person), ...extra });

  const computer = (name, person, extra) =>
    world.insert("computers", {
      id: world.id(`computer-${name}`),
      spaceId: world.id("work"),
      userId: world.id(person),
      kind: "docker",
      scope: "dedicated",
      scopeKey: `bot:${world.id(name)}`,
      homeKey: world.id(name),
      updatedAt: ago(1),
      ...extra,
    });
  const bot = async (name, person, extra = {}, space = "work") => {
    await world.bot(name, person, space, { updatedAt: ago(1), ...extra });
    const of = { spaceId: world.id(space), userId: world.id(person) };
    await world.thread(`chat-${name}`, name, of);
  };
  const on = (name) => ({ computerId: world.id(`computer-${name}`) });

  // All colors but one, some as they were stored before.
  const worn = ["white", "#8b5cf6", "Emerald", "#f97316", "#1CC3B0::shape_1"];
  const more = ["#2A92FE", "yellow", "#A27952", "#FF3E51", "#94A3B8::wear_mail.none.dj"];
  for (const [index, color] of [...worn, ...more, PICTURE, FILE, "none"].entries())
    await bot(`worn-${index}`, "owner", { color, position: index * 2 }, "colors");
  await bot("worn-archived", "owner", { color: "#FF5EB1", archivedAt: ago(1) }, "colors");

  // One private bot's chat and an archived bot, of which the first counts.
  await computer("rents", "renter");
  await bot("rents", "renter", on("rents"));
  await bot("personal", "owner", { conversationMode: "private" });
  await computer("member", "renter", {
    ...{ scope: "member", scopeKey: world.id("member"), memberBotId: world.id("personal") },
  });
  await computer("rested", "renter");
  await bot("rested", "renter", { ...on("rested"), archivedAt: ago(1) });
  // A computer that went to the Space's owner when its person left.
  const team = `${world.id("ownerless")}:${world.id("maker")}`;
  await computer("handed", "owner", {
    ...{ spaceId: world.id("ownerless"), scope: "team", scopeKey: world.id("handed") },
    homeKey: `team-${createHash("sha256").update(team).digest("hex").slice(0, 32)}`,
  });

  // Bots made with a key.
  await bot("keyed", "maker", { spawnKey: "taken", disabledBuiltinTools: ["ask_user"] });
  await bot("keyed-old", "maker", { spawnKey: "old", archivedAt: ago(1) });
  const own = { conversationMode: "private", disabledBuiltinTools: ["update_bot"] };
  await bot("keyed-private", "owner", { spawnKey: "private", ...own });
  await bot("keyed-hidden", "owner", { spawnKey: "hidden", access: "selected" });
  for (const [name, extra] of [
    ["kept-old", { archivedAt: ago(1) }],
    ["kept-other", {}],
  ])
    await bot(name, "maker", { ...extra, spawnKey: kept(world, name) });

  // Bots to copy.
  await computer("own", "full");
  await bot("full-of-it", "maker", {
    ...{ name: `${"n".repeat(73)}😀 more`, description: "What", instructions: "How" },
    ...{ notifyOnFinish: false, dailyCheckIns: false, fleetManagement: false, replyMode: "chat" },
    ...{ avatarSet: "matte", avatarSetPinned: true, color: "#123456", pinned: true },
    ...{ modelProvider: "openai", modelId: "gpt-5.2", thinkingLevel: "high", autoSpeak: true },
    modelCredentialId: world.id("maker-connection-0"),
    disabledBuiltinTools: ["update_bot", "ask_user", "shell"],
    spawnKey: "copied",
    ...on("own"),
  });
  await bot("picture", "owner", { name: " ", color: PICTURE, avatarSet: "odd" });
  await bot("half", "owner", { modelId: "gpt-5.2", thinkingLevel: "low", replyMode: "odd" });
  await bot("no-model", "owner", {
    modelProvider: "openai",
    modelCredentialId: world.id("owner-connection-0"),
  });
  await bot("secret", "owner", { access: "selected" });
  await bot("archived", "owner", { archivedAt: ago(1) });
  await bot("chatless-source", "owner");
  await world.owner.query(`DELETE FROM "threads" WHERE "id" = $1`, [
    world.id("chat-chatless-source"),
  ]);
  for (const [index, slug] of ["wiki", "code"].entries()) {
    const id = world.id(`server-${slug}`);
    const of = { spaceId: world.id("work"), userId: world.id("maker") };
    const at = { updatedAt: ago(1) };
    await world.insert("mcp_servers", { id, slug, name: slug, transport: "http", ...of, ...at });
    for (const person of ["maker", "owner"])
      await world.insert("bot_mcp_servers", {
        ...{ id: world.id(`given-${slug}-${person}`), serverId: id, ...at },
        ...{ ...of, userId: world.id(person), botId: world.id("full-of-it") },
        ...{ allowAllTools: index === 0, allowedTools: JSON.stringify(index ? ["read", "x"] : []) },
      });
  }
}

const within = (space) => ({
  headers: (world) => (space ? { "x-rakazo-space-id": world.id(space) } : {}),
});
/** What no other answer shows: that a look that was drawn is one of those that may be. */
const looks =
  ({ family, seeded }) =>
  (_world, bot) => {
    if (!bot.id) throw new Error(`no bot was made: ${JSON.stringify(bot)}`);
    const drawn = avatarIdentitySeed(bot.id) % 10;
    const fits = family === undefined ? drawn !== 6 : drawn === family;
    const right = seeded
      ? bot.color === seededLogoAvatarColor(bot.id)
      : PALETTE.includes(bot.color);
    if (!fits || !right) throw new Error(`${bot.id} was not to look like that: ${bot.color}`);
  };
const make = (as, input, extra = {}, space = "work") => ({
  call: "bots/create",
  name: `create ${as} in ${space} ${extra.name ?? JSON.stringify(input).slice(0, 120)}`,
  as,
  input: typeof input === "function" ? input : { name: "New", ...input },
  ...within(space),
  drawn: /(?<="color":")#[0-9A-F]{6}(?=")/g,
  ...extra,
});
const good = (as, input, extra = {}, space = "work") =>
  make(as, input, { save: looks({}), ...extra }, space);
const refused = (as, input, extra, space) => make(as, input, extra, space);

const names = [
  ...["  Spaced  ", "cmaaaaaaaaaaaaaaaaaaaaaaaa", "!!!", "\u202eabc\u0000", "😀", "n".repeat(80)],
  ...["7f3b8a5e-4c2d-4f1e-9a6b-1c2d3e4f5a6b", "É", "new\nline"],
].map((name) => good("maker", { name }));
const invalid = [
  ...[{ name: " " }, { name: "n".repeat(81) }, { id: "short" }, { spawnKey: "avatar-designer:x" }],
  ...[{ spawnKey: " " }, { avatarFamily: 10 }, { avatarFamily: 1.5 }, { color: "nothing" }],
  ...[{ computerMode: "member" }, { conversationMode: "odd" }, { description: "d".repeat(4_001) }],
].map((input) => refused("maker", input));
const choices = [
  good("maker", { description: "What", instructions: "How\u0000", notifyOnFinish: false }),
  good("maker", { dailyCheckIns: false, fleetManagement: false, avatarSet: "matte" }),
  good("maker", { dailyCheckIns: true, fleetManagement: true, computerMode: "team" }),
  good("maker", { conversationMode: "private" }),
  good("maker", { conversationMode: "shared", title: "Ignored" }),
  ...["#123abc", "#A97EFE::shape_3", "#A97EFE::wear_mail.none.dj", PICTURE].map((color) =>
    make("owner", { color }, { drawn: false }),
  ),
  ...[0, 5, 6, 8].map((family) =>
    good("owner", { avatarFamily: family }, { save: looks({ family }) }),
  ),
  good("long", {}, { save: looks({ seeded: true }) }),
  good("long", { avatarFamily: 6 }, { save: looks({ seeded: true, family: 6 }) }),
  make("long", { color: "#123456" }, { drawn: false }),
  good("odd", {}),
  good("nameless", {}),
  good("silent", {}),
];
const reserve = (as, name, extra = {}) =>
  make(as, (world) => ({ name: "Kept", id: kept(world, name) }), { name: `id ${name}`, ...extra });
const again = [
  reserve("maker", "mine"),
  reserve("maker", "mine"),
  reserve("owner", "mine"),
  reserve("maker", "kept-old"),
  reserve("maker", "kept-other"),
  make("maker", (world) => ({ name: "Two", id: kept(world, "two"), spawnKey: "both" }), {
    name: "an id and a key",
  }),
  make("maker", (world) => ({ name: "Two", id: kept(world, "two"), spawnKey: "both" }), {
    name: "an id and a key again",
  }),
  make("maker", (world) => ({ name: "Two", id: kept(world, "three"), spawnKey: "both" }), {
    name: "another id and a key",
  }),
  good("maker", { spawnKey: " fresh " }),
  good("maker", { spawnKey: "fresh", name: "Again" }),
  good("owner", { spawnKey: "fresh", name: "Again" }),
  make("maker", { spawnKey: "taken" }, { drawn: false }),
  good("maker", { spawnKey: "old" }),
  good("maker", { spawnKey: "old" }),
  make("maker", { spawnKey: "private" }, { drawn: false }),
  make("maker", { spawnKey: "private" }, { drawn: false }),
  make("maker", { spawnKey: "hidden" }),
  make("owner", { spawnKey: "hidden" }, { drawn: false }),
];
const archiveFirst = (world) =>
  world.owner.query(
    `UPDATE "bots" SET "archivedAt" = now() WHERE "spaceId" = $1 AND "spawnKey" IS NOT NULL`,
    [world.id("first")],
  );
const places = [
  refused("guest", {}),
  refused("maker", {}, {}, "missing"),
  refused("silent", {}, {}, "locked"),
  refused("maker", {}, {}, "locked"),
  good("owner", {}, {}, "locked"),
  good("owner", {}, {}, "modelled"),
  refused("owner", {}, {}, "leaving"),
  refused("owner", {}, {}, "resting"),
  // The one color nobody has, and the next, which is any that two bots do not have.
  make("owner", {}, { drawn: false }, "colors"),
  good("owner", {}, {}, "colors"),
  good("maker", { spawnKey: "onboarding:first" }, {}, "first"),
  good("owner", { spawnKey: "onboarding:first" }, { before: archiveFirst }, "first"),
  good("owner", { name: "Not the first" }, {}, "first"),
  // Whoever asks has the computer of a Space nobody owns, but not the one they left behind.
  good("maker", {}, {}, "ownerless"),
  good("maker", {}, {}, "ownerless"),
];
/** This server lets one person have five computers in use. */
const alone = (as, count) =>
  Array.from({ length: count }, () => good(as, { computerMode: "dedicated" }));
const computers = [
  ...alone("full", 4),
  refused("full", { computerMode: "dedicated" }),
  refused("full", { computerMode: "team" }, {}, "ownerless"),
  good("full", { computerMode: "team" }),
  ...alone("renter", 3),
  refused("renter", { computerMode: "dedicated" }),
  refused("renter", {}, {}, "ownerless"),
  good("silent", { computerMode: "dedicated" }, { before: saved({ computerHost: "this-mac" }) }),
  good("silent", { computerMode: "dedicated" }, { before: saved({ computerHost: "odd" }) }),
  refused("silent", { computerMode: "dedicated" }, { before: saved(null) }),
];
const copy = (as, bot, extra = {}) => ({
  call: "bots/duplicate",
  name: `duplicate ${as} ${bot}`,
  as,
  input: (world) => ({ botId: world.id(bot) }),
  ...within("work"),
  ...extra,
});
const copies = [
  copy("maker", "full-of-it"),
  copy("nameless", "full-of-it"),
  copy("renter", "full-of-it"),
  ...["picture", "half", "no-model", "personal", "secret"].map((bot) => copy("owner", bot)),
  ...["personal", "secret", "archived", "chatless-source", "missing", "worn-0"].map((bot) =>
    copy("maker", bot),
  ),
  copy("owner", "personal"),
  copy("odd", "keyed"),
];

export const steps = [
  ...names,
  ...invalid,
  ...choices,
  ...again,
  ...places,
  ...computers,
  ...copies,
];
export const tables = [
  ...["threads", "browser_profiles", "memory_documents", "bot_mcp_servers"],
  ...["runs", "tasks", "space_members", "audit_events"],
];
const SAID = PALETTE.map((hex) => `'${hex}'`).join(", ");
export const queries = {
  bots: `SELECT to_jsonb(bot) || jsonb_build_object('color', CASE WHEN bot."color" IN (${SAID})
      THEN 'one of the palette' ELSE bot."color" END) AS row
    FROM "bots" AS bot WHERE bot."spaceId" LIKE $1`,
  computers: `SELECT to_jsonb(computer) - 'homeKey' || jsonb_build_object(
      'home', CASE computer."homeKey"
        WHEN 'team-' || left(encode(sha256(convert_to(computer."spaceId" || ':' || computer."userId", 'UTF8')), 'hex'), 32)
          THEN 'its own'
        WHEN used."id" THEN 'its bot''s'
        ELSE regexp_replace(computer."homeKey", '^team-[0-9a-f]{32}$', 'a new one') END,
      'bots', (SELECT count(*) FROM "bots" WHERE "computerId" = computer."id")) AS row
    FROM "computers" AS computer LEFT JOIN "bots" AS used ON computer."scopeKey" = 'bot:' || used."id"
    WHERE computer."spaceId" LIKE $1`,
};
export const requests = (world) => [
  world.open("memoryDocument", "content"),
  world.open("task", "prompt"),
];
