import { ago } from "../../world.mjs";

const PHOTO = "data:image/png;base64,iVBORw0KGgo=";
const text = (words) => ({ kind: "text", text: words });

export async function seed(world) {
  const id = (name) => world.id(`nav-${name}`);
  const person = async (name, organization, extra) => {
    await world.person(`nav-${name}`, extra);
    if (organization) await world.session(`nav-${name}`, `nav-${name}`, organization);
  };
  await person("wide", "nav-first", { unifiedInbox: true });
  await person("mate", "nav-first", { unifiedInbox: true });
  await person("visitor", "nav-own", { unifiedInbox: true });
  await person("new", "nav-new");
  await person("maker", "nav-made");
  await person("cleaner", "nav-cleaned");
  await world.organization("nav-first", { "nav-wide": "owner", "nav-mate": "member" });
  await world.organization("nav-second", { "nav-wide": "member", "nav-mate": "owner" });
  await world.organization("nav-own", { "nav-visitor": "owner" });
  await world.organization("nav-new", { "nav-new": "owner" });
  await world.organization("nav-made", { "nav-maker": "owner" });
  await world.organization("nav-elsewhere", { "nav-maker": "member" });
  await world.organization("nav-cleaned", { "nav-cleaner": "owner" });
  // Made at sign-up and never used, so no inbox names it.
  const slug = `user-${id("wide").slice(0, 12)}`;
  await world.organization("nav-unused", { "nav-wide": "owner" });
  await world.owner.query(`UPDATE "organization" SET "slug" = $2 WHERE "id" = $1`, [
    id("unused"),
    slug,
  ]);

  await world.space("nav-main", "nav-first", ["nav-wide", "nav-mate"], { isDefault: true });
  await world.space("nav-mates", "nav-first", ["nav-mate", "nav-wide"]);
  await world.space("nav-stopped", "nav-first", ["nav-wide"], { pausedAt: ago(1) });
  await world.space("nav-leaving", "nav-first", ["nav-wide"], { deletingAt: new Date() });
  await world.space("nav-stuck", "nav-first", ["nav-wide"], { deletingAt: ago(1) });
  await world.space("nav-far", "nav-second", ["nav-mate", "nav-wide"], { isDefault: true });
  await world.space("nav-spare", "nav-unused", ["nav-wide"], { isDefault: true });
  await world.space("nav-own", "nav-own", ["nav-visitor"], { isDefault: true });
  for (const [name, one] of [
    ["new", "new"],
    ["made", "maker"],
    ["cleaned", "cleaner"],
  ])
    await world.space(`nav-${name}`, `nav-${name}`, [`nav-${one}`], { isDefault: true });
  await world.space("nav-elsewhere", "nav-elsewhere", ["nav-maker"], {
    isDefault: true,
    createdByUserId: id("maker"),
  });
  await world.insert("member", {
    id: id("visit"),
    organizationId: id("first"),
    userId: id("visitor"),
    role: "guest",
    createdAt: ago(1),
  });
  await world.insert("space_members", {
    id: id("visits"),
    spaceId: id("mates"),
    organizationId: id("first"),
    userId: id("visitor"),
    createdAt: ago(1),
  });
  for (const [space, one] of [
    ["main", "wide"],
    ["stuck", "wide"],
    ["leaving", "wide"],
    ["mates", "mate"],
    ["far", "mate"],
    ["own", "visitor"],
    ["new", "new"],
  ])
    await world.owner.query(
      `UPDATE "space_members" SET "role" = 'owner' WHERE "spaceId" = $1 AND "userId" = $2`,
      [id(space), id(one)],
    );
  // Nothing orders two Spaces joined at the same moment.
  await world.owner.query(
    `UPDATE "space_members" AS placed SET "createdAt" = placed."createdAt" + one.place * interval '1 second'
      FROM (SELECT "id", row_number() OVER (ORDER BY "spaceId", "id") AS place FROM "space_members"
        WHERE "spaceId" LIKE $1) AS one WHERE one."id" = placed."id"`,
    [`${id("")}%`],
  );
  await world.insert("bot_deletions", {
    id: id("deleted"),
    spaceId: id("cleaned"),
    name: "Old",
    deletedByUserId: id("cleaner"),
    memoriesPreserved: false,
  });
  await world.bot("nav-early", "nav-maker", "nav-elsewhere");
  await world.thread("nav-early", "nav-early", { spaceId: id("elsewhere"), userId: id("maker") });

  let position = 0;
  const said = (thread, seq, blocks, extra) =>
    world.insert("messages", {
      id: `${id(thread)}-${seq}`,
      threadId: id(thread),
      seq,
      role: "bot",
      blocks: JSON.stringify(blocks),
      createdAt: ago(1 - seq / 1_000),
      ...extra,
    });
  const bot = async (name, person, space, extra = {}, messages = []) => {
    position += 1;
    await world.bot(`nav-${name}`, `nav-${person}`, `nav-${space}`, { position, ...extra });
    await world.thread(`nav-${name}`, `nav-${name}`, {
      spaceId: id(space),
      userId: id(person),
    });
    for (const [seq, blocks] of messages.entries()) await said(name, seq, blocks);
  };
  await bot("here", "wide", "main", { color: PHOTO }, [
    [text("Before the call")],
    [{ kind: "voice_call", title: "Call", farewell: "" }],
  ]);
  await bot("plain", "mate", "mates", { color: PHOTO, notifyOnFinish: false }, [
    [text("**Newest**")],
    [{ kind: "voice_call", title: "Call", farewell: "" }],
  ]);
  await bot("odd-photo", "mate", "mates", { color: `${PHOTO}==`, avatarSet: "gone" }, [
    [{ kind: "delivery" }, text("A prompt")],
  ]);
  await bot("svg", "wide", "mates", { color: "data:image/svg;base64,aaaa", spaceRole: "user" }, [
    [{ kind: "voice_call", title: "Call", farewell: "" }],
  ]);
  await bot("closed", "mate", "mates", { spaceRole: "user" });
  await bot("pinned", "mate", "mates", { pinned: true, parentBotId: id("plain") });
  await bot("restricted", "mate", "mates", { access: "selected" });
  await bot("editable", "mate", "mates", { access: "selected" });
  await bot("usable", "mate", "mates", { access: "selected" });
  await bot("archived", "mate", "mates", { archivedAt: ago(1) });
  await bot("private", "mate", "mates", { conversationMode: "private" }, [[text("Shared")]]);
  await bot("far", "mate", "far", { conversationMode: "private" });
  await bot("stopped", "wide", "stopped", { color: PHOTO });
  await bot("spare", "mate", "far");
  for (const [name, role] of [
    ["editable", "editor"],
    ["usable", "user"],
  ])
    await world.insert("bot_members", {
      spaceId: id("mates"),
      botId: id(name),
      userId: id("wide"),
      role,
    });
  for (const [name, bot] of [
    ["daily", "plain"],
    ["weekly", "here"],
  ])
    await world.insert("routines", {
      id: id(name),
      spaceId: id(bot === "here" ? "main" : "mates"),
      botId: id(bot),
      userId: id("mate"),
      name,
      prompt: "Hello",
      crons: ["0 9 * * 1"],
      timezone: "UTC",
      updatedAt: ago(1),
    });
  const run = (name, bot, thread, extra) =>
    world.run(`nav-${name}`, `nav-${bot}`, `nav-${thread}`, "nav-mate", {
      spaceId: id("mates"),
      ...extra,
    });
  await run("failed", "plain", "plain", { status: "failed" });
  await run("waits", "pinned", "pinned", { status: "failed", createdAt: ago(1) });
  await run("asks", "pinned", "pinned", { status: "waiting_input", createdAt: ago(3) });
  await run("quiet", "closed", "closed", { status: "running", trigger: "tickets" });
  await world.insert("threads", {
    id: id("mates-own"),
    spaceId: id("mates"),
    memberBotId: id("private"),
    memberUserId: id("mate"),
    userId: id("mate"),
  });
  await run("hidden", "private", "mates-own", { status: "running" });
  const state = (thread, person, space, extra) =>
    world.insert("thread_reads", {
      threadId: id(thread),
      userId: id(person),
      spaceId: id(space),
      ...extra,
    });
  await state("plain", "wide", "mates", { unread: true, muted: false, snoozedUntil: ago(-2) });
  await state("svg", "wide", "mates", { unread: false, muted: true });

  const group = async (name, space, members, extra = {}, messages = []) => {
    await world.insert("chat_groups", {
      id: id(name),
      spaceId: id(space),
      userId: id("mate"),
      name,
      updatedAt: ago(9 - messages.length),
      ...extra,
    });
    for (const [index, member] of members.entries())
      await world.insert("chat_group_members", {
        id: id(`${name}-${member}`),
        groupId: id(name),
        botId: id(member),
        createdAt: ago(3 - index),
      });
    await world.insert("threads", {
      id: id(name),
      spaceId: id(space),
      groupId: id(name),
      userId: id("mate"),
    });
    for (const [seq, blocks] of messages.entries()) await said(name, seq, blocks);
  };
  await group("team", "mates", ["plain", "svg", "archived"], {}, [[text("Hello")]]);
  await group("tacked", "mates", ["plain", "svg"], { pinned: true });
  await group("small", "mates", ["plain", "archived"]);
  await group("away", "mates", ["plain", "svg"], { archivedAt: ago(1) });
  await state("team", "wide", "mates", { unread: true });
  for (const [index, [name, space]] of [
    ["Second", "mates"],
    ["First", "mates"],
    ["Here", "main"],
  ].entries())
    await world.insert("bot_sections", {
      id: id(`section-${name}`),
      spaceId: id(space),
      name,
      userId: id("mate"),
      position: 2 - index,
      createdAt: ago(3),
      updatedAt: ago(2),
    });

  const conversation = async (name, bot, space, extra = {}, messages = []) => {
    await world.insert("external_conversations", {
      id: id(name),
      provider: "slack",
      workspaceId: id("workspace"),
      externalKey: id(name),
      conversationId: name,
      spaceId: id(space),
      botId: id(bot),
      userId: id("mate"),
      updatedAt: ago(5 - messages.length),
      ...extra,
    });
    await world.insert("threads", {
      id: id(name),
      spaceId: id(space),
      externalConversationId: id(name),
      userId: id("mate"),
    });
    for (const [index, [senderId, senderName, senderIsBot]] of messages.entries())
      await world.insert("external_messages", {
        id: id(`${name}-${index}`),
        externalConversationId: id(name),
        providerEventId: `${index}`,
        senderId,
        senderName,
        senderIsBot,
        content: "Hi",
        createdAt: ago(3 - index / 10),
        updatedAt: ago(1),
      });
  };
  await conversation(
    "channel",
    "plain",
    "mates",
    {
      displayName: "#general",
      participantNames: ["A", "B"],
      teamChatAmbientEnabled: true,
      teamChatRules: "Be kind",
      automatedSenderPolicies: JSON.stringify({
        " u1 ": { name: "N ", mode: "rollup", rollupHours: 4, more: 1 },
      }),
    },
    [
      ["u1", "Old name", true],
      ["u2", "Other", true],
      ["u3", "A person", false],
      ["u1", "New name", true],
    ],
  );
  await said("channel", 0, [text("From the channel")]);
  await state("channel", "wide", "mates", { unread: true });
  await conversation("restricted-channel", "restricted", "mates");
  await conversation("archived-channel", "archived", "mates");
  await conversation("here-channel", "here", "main");
}

const list = (as, input, extra = {}) => ({
  call: "spaces/list",
  as,
  name: `spaces/list ${as} ${JSON.stringify(input) ?? ""}`,
  input,
  ...extra,
});
const within = (space) => ({
  name: `spaces/list within ${space}`,
  headers: (world) => ({ "x-rakazo-space-id": world.id(space) }),
});

/** What an app opens with, given the bot or group it last showed. */
const open = (as, asked = {}, space) => ({
  call: "bootstrap",
  as,
  name: `bootstrap ${as} ${JSON.stringify(asked)} in ${space ?? "home"}`,
  input: (world) => {
    const named = ["botId", "groupId"].filter((key) => asked[key]);
    return { ...asked, ...Object.fromEntries(named.map((key) => [key, world.id(asked[key])])) };
  },
  ...(space && { headers: (world) => ({ "x-rakazo-space-id": world.id(space) }) }),
});

export const steps = [
  ..."ann bob cat".split(" ").map((as) => list(as)),
  list("ann", { avatarFiles: true, inbox: true }),
  list("nav-wide"),
  list("nav-wide", { avatarFiles: true }),
  list("nav-wide", { inbox: true }),
  list("nav-wide", { avatarFiles: true, inbox: true }, within("nav-mates")),
  list("nav-wide", { inbox: true }, within("nav-spare")),
  list("nav-wide", { avatarFiles: true }, within("nav-stopped")),
  list("nav-mate", { avatarFiles: true, inbox: true }),
  list("nav-visitor", { inbox: true }),
  list("nav-visitor", { inbox: true }, within("nav-mates")),
  list("nav-new", { inbox: true }),
  list("nav-maker"),
  list("nav-maker", undefined, within("nav-elsewhere")),
  list("nav-cleaner"),
  ..."ann bob cat nav-visitor nav-new nav-maker nav-cleaner".split(" ").map((as) => open(as)),
  open("nav-wide", { inbox: true }),
  open("nav-wide", { inbox: false }, "nav-mates"),
  ...["plain", "svg", "private", "archived", "restricted", "here", "far"].map((name) =>
    open("nav-wide", { botId: `nav-${name}` }, "nav-mates"),
  ),
  ...["plain", "svg", "here", "archived", "far"].map((name) =>
    open("nav-wide", { botId: `nav-${name}` }),
  ),
  ...["plain", "spare", "archived", "here"].map((name) =>
    open("nav-mate", { botId: `nav-${name}` }, "nav-far"),
  ),
  ...["team", "small", "away", "never"].flatMap((name) => [
    open("nav-wide", { groupId: `nav-${name}` }),
    open("nav-mate", { groupId: `nav-${name}`, botId: "nav-pinned" }, "nav-mates"),
  ]),
  open("nav-maker", { groupId: "nav-team", botId: "nav-early" }),
  open("nav-wide", {}, "nav-stopped"),
  { call: "bootstrap", as: "nav-wide", input: { botId: "" } },
  { call: "bootstrap", as: "nav-wide", input: { inbox: "yes" } },
];

export const tables = ["threads"];
