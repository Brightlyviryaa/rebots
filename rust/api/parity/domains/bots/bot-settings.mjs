// Who uses a bot, the order of bots, and everything a bot's settings change apart from its model.
import { randomUUID } from "node:crypto";
import { ago } from "../../world.mjs";

const PEOPLE = ["owner", "maker", "editor", "user", "other", "admin", "outsider", "guest"];
const VERSIONS = ["Newest", "Older", "x".repeat(20_001)];

export async function seed(world) {
  for (const person of PEOPLE) await world.person(person);
  await world.person("nameless", { name: "" });
  await world.organization("firm", {
    ...{ owner: "owner", maker: "member", editor: "member", user: "member", other: "member" },
    ...{ admin: "admin", outsider: "member", guest: "guest", nameless: "member" },
  });
  const inside = ["owner", "maker", "editor", "user", "other"];
  await world.space("lobby", "firm", ["owner"], { isDefault: true });
  await world.space("work", "firm", inside);
  await world.space("own", "firm", ["admin", "maker"]);
  await world.space("roster", "firm", ["owner", "maker"]);
  await world.space("limit", "firm", ["owner", "maker"]);
  for (const [space, person] of [
    ["work", "owner"],
    ["own", "admin"],
    ["roster", "owner"],
    ["limit", "owner"],
  ])
    await world.owner.query(`UPDATE "space_members" SET "role" = 'owner' WHERE "id" = $1`, [
      world.id(`${space}-${person}`),
    ]);
  for (const person of [...inside, "admin"]) await world.session(person, person, "firm");

  const computer = (name, extra = {}) =>
    world.insert("computers", {
      id: world.id(`computer-${name}`),
      spaceId: world.id("work"),
      userId: world.id("maker"),
      kind: "docker",
      scope: "dedicated",
      scopeKey: world.id(name),
      homeKey: world.id(name),
      updatedAt: ago(1),
      ...extra,
    });
  await computer("team", { scope: "team" });
  await computer("dedicated");
  const bot = async (name, extra = {}, { space = "work", person = "maker" } = {}) => {
    await world.bot(name, person, space, extra);
    const of = { spaceId: world.id(space), userId: world.id(person) };
    await world.thread(`chat-${name}`, name, { ...of, nextMessageSeq: 5, nextEventSeq: 3 });
  };
  const chosen = async (name, people) => {
    for (const [index, [person, role]] of Object.entries(people).entries())
      await world.insert("bot_members", {
        spaceId: world.id("work"),
        botId: world.id(name),
        userId: world.id(person),
        role,
        createdAt: ago(9 - index),
      });
  };
  const own = (name, person, space = "work") =>
    world.insert("threads", {
      id: world.id(`chat-${name}-${person}`),
      spaceId: world.id(space),
      userId: world.id(person),
      memberBotId: world.id(name),
      memberUserId: world.id(person),
      nextMessageSeq: 9,
    });
  const mute = (thread, person, muted) =>
    world.insert("thread_reads", {
      threadId: world.id(thread),
      userId: world.id(person),
      spaceId: world.id("work"),
      lastReadSeq: 1,
      muted,
    });

  // Who may use them.
  await bot("open", { computerId: world.id("computer-dedicated") });
  await bot("uses", { spaceRole: "user" });
  await bot("kept", { access: "selected" });
  await chosen("kept", { editor: "editor", user: "user" });
  await bot("closed", { access: "selected" });
  await bot("grouped");
  await bot("switching", { computerSwitching: true });
  await bot("teamed", { computerId: world.id("computer-team") });
  await bot("personal", { conversationMode: "private" });
  await bot("personal-kept", { conversationMode: "private", access: "selected" });
  await bot("admins", { conversationMode: "private" }, { space: "own", person: "admin" });
  await bot("bare");
  await bot("gone", { archivedAt: ago(1) });
  await world.insert("chat_groups", {
    id: world.id("group"),
    spaceId: world.id("work"),
    userId: world.id("maker"),
    name: "Group",
    updatedAt: ago(1),
  });
  for (const member of ["grouped", "switching"])
    await world.insert("chat_group_members", {
      id: world.id(`member-${member}`),
      groupId: world.id("group"),
      botId: world.id(member),
    });
  await world.insert("threads", {
    id: world.id("chat-group"),
    spaceId: world.id("work"),
    userId: world.id("maker"),
    groupId: world.id("group"),
  });

  // Meetings that a bot joins for people who may lose it.
  const calendar = async (person) => {
    const id = world.id(`calendar-${person}`);
    await world.insert("meeting_calendar_connections", {
      id,
      spaceId: world.id("work"),
      userId: world.id(person),
      provider: "recall",
    });
    const rule = { connectionId: id, scope: "calendar", botId: world.id("open") };
    await world.insert("meeting_calendar_rules", { ...rule, targetId: "all" });
    for (const [name, startsAt] of [
      ["past", ago(1)],
      ["next", ago(-1)],
    ]) {
      const session = world.id(`meeting-${person}-${name}`);
      await world.insert("meeting_sessions", {
        id: session,
        spaceId: world.id("work"),
        botId: world.id("open"),
        userId: world.id(person),
        provider: "recall",
        platform: "zoom",
        status: "scheduled",
        expiresAt: ago(-3),
      });
      await world.insert("meeting_calendar_bookings", {
        connectionId: id,
        eventId: name,
        sessionId: session,
        startsAt,
        configDigest: "digest",
      });
    }
  };
  for (const person of ["maker", "editor", "user", "other"]) await calendar(person);

  // Their order.
  for (const [index, name] of ["first", "second", "third", "fourth"].entries())
    await bot(
      `row-${name}`,
      { position: index * 2, pinned: name === "third", access: index === 3 ? "selected" : "space" },
      { space: "roster", person: "owner" },
    );
  for (const name of ["one", "two", "three"])
    await bot(`tie-${name}`, {}, { space: "own", person: "admin" });

  // Their settings.
  await world.insert("bot_sections", {
    id: world.id("section"),
    spaceId: world.id("work"),
    userId: world.id("owner"),
    name: "Section",
    updatedAt: ago(1),
  });
  await world.insert("bot_sections", {
    id: world.id("section-elsewhere"),
    spaceId: world.id("roster"),
    userId: world.id("owner"),
    name: "Section",
    updatedAt: ago(1),
  });
  const history = VERSIONS.map((instructions, index) => ({
    id: randomUUID(),
    instructions,
    reason: "Manual edit",
    createdAt: ago(index + 1).toISOString(),
  }));
  world.history = history;
  const stored = { instructionHistory: JSON.stringify(history) };
  await bot("plain", { ...stored, instructions: "Now", color: "#336699" });
  await bot("long", {
    instructionHistory: JSON.stringify(
      Array.from({ length: 20 }, (_, at) => ({ ...history[0], id: `v${at}` })),
    ),
  });
  await bot("broken", { instructionHistory: JSON.stringify([{ id: 4 }]) });
  await bot("tools", {
    disabledBuiltinTools: ["service_search", "bash", "from_later", "read_memory_archive", "bash"],
  });
  await bot("quiet", { notifyOnFinish: false });
  await bot("heard");
  await mute("chat-heard", "maker", true);
  await mute("chat-heard", "user", false);
  await bot("private", { conversationMode: "private" });
  await own("private", "maker");
  await own("private", "user");
  await mute("chat-private-user", "user", true);
  await bot("private-new", { conversationMode: "private" });
  await world.bot("chatless", "maker", "work");
  // Bots that change who sees their chats.
  for (const name of ["to-private", "to-shared", "busy", "asking", "asked", "in-group", "taught"])
    await bot(
      name,
      name === "to-shared" || name === "asked" ? { conversationMode: "private" } : {},
    );
  await mute("chat-to-private", "maker", true);
  await mute("chat-to-private", "user", false);
  await mute("chat-to-private", "editor", null);
  await own("to-private", "user");
  await own("to-shared", "maker");
  await own("to-shared", "user");
  await own("to-shared", "other");
  await mute("chat-to-shared-maker", "maker", false);
  await mute("chat-to-shared-user", "user", true);
  await mute("chat-to-shared", "user", false);
  await computer("member", {
    scope: "member",
    memberBotId: world.id("to-shared"),
    userId: world.id("user"),
  });
  for (const person of ["maker", "user"]) {
    const of = {
      userId: world.id(person),
      spaceId: world.id("work"),
      botId: world.id("to-shared"),
    };
    await world.insert("messaging_link_codes", {
      ...of,
      id: world.id(`code-${person}`),
      code: world.id(`code-${person}`),
      expiresAt: ago(-1),
    });
    await world.insert("messaging_identities", {
      ...of,
      id: world.id(`identity-${person}`),
      address: world.id(`address-${person}`),
      provider: "telegram",
      updatedAt: ago(1),
    });
  }
  await own("asked", "user");
  const run = (name, bot, thread, status, person = "maker") =>
    world.run(name, bot, thread, person, { status, spaceId: world.id("work") });
  await run("run-busy", "busy", "chat-busy", "running");
  await run("run-asking", "asking", "chat-asking", "waiting_input");
  await run("run-asked", "asked", "chat-asked-user", "waiting_input", "user");
  await run("run-in-group", "in-group", "chat-group", "running");
  await world.insert("taught_skills", {
    id: world.id("lesson"),
    spaceId: world.id("work"),
    botId: world.id("taught"),
    userId: world.id("maker"),
    goal: "Learn",
    status: "recording",
    updatedAt: ago(1),
  });
  // Bots of someone whose usual style is another one.
  await world.owner.query(`UPDATE "user" SET "botAvatarSet" = 'birds' WHERE "id" = $1`, [
    world.id("editor"),
  ]);
  await bot("styled", { avatarSet: "matte", avatarSetPinned: true }, { person: "editor" });
  await world.owner.query(`UPDATE "user" SET "botAvatarSet" = 'later' WHERE "id" = $1`, [
    world.id("other"),
  ]);
  await bot("later", {}, { person: "other" });
}

const at = (space) => (world) => ({ "x-rakazo-space-id": world.id(space) });
const step = (call, as, bot, input = {}, { space = "work", ...extra } = {}) => ({
  call: `bots/${call}`,
  name: `${call} ${as} ${bot} ${JSON.stringify(typeof input === "function" ? {} : input).slice(0, 160)}`,
  as,
  headers: at(space),
  input: (world) => ({
    botId: world.id(bot),
    ...(typeof input === "function" ? input(world) : input),
  }),
  ...extra,
});
const members = (people) => (world) =>
  Object.entries(people).map(([person, role]) => ({ userId: world.id(person), role }));
const access = (as, bot, access, people = {}, extra = {}) => ({
  ...step("setAccess", as, bot, (world) => ({
    access,
    members: members(people)(world),
    ...(typeof extra === "function" ? extra(world) : extra),
  })),
  name: `setAccess ${as} ${bot} ${access} ${Object.entries(people)} ${typeof extra === "function" ? "as seen" : JSON.stringify(extra)}`,
});
const see = (as, bot, extra) =>
  step("getAccess", as, bot, {}, { save: (world, seen) => (world.saved.access = seen), ...extra });
const seen = (world) => ({ expectedUpdatedAt: world.saved.access.updatedAt });
const share = (as, bot, person, extra = {}, space = "own") =>
  step("distribute", as, bot, (world) => ({ userId: world.id(person), ...seen(world), ...extra }), {
    space,
    name: `distribute ${as} ${bot} ${person} ${JSON.stringify(extra)}`,
  });

const accesses = [
  ...[
    "open",
    "uses",
    "kept",
    "closed",
    "grouped",
    "switching",
    "teamed",
    "personal",
    "gone",
  ].flatMap((bot) => ["owner", "maker", "editor", "other"].map((as) => see(as, bot))),
  see("owner", "missing"),
  see("admin", "admins", { space: "own" }),
  see("maker", "admins", { space: "own" }),
  // Sharing a private bot with the organization.
  see("admin", "admins", { space: "own" }),
  share("admin", "admins", "outsider"),
  share("admin", "admins", "outsider"),
  see("admin", "admins", { space: "own" }),
  share("admin", "admins", "nameless"),
  see("admin", "admins", { space: "own" }),
  share("admin", "admins", "guest"),
  share("admin", "admins", "cat"),
  share("admin", "admins", "user", { expectedUpdatedAt: "2026-01-01T00:00:00.000Z" }),
  share("maker", "admins", "user"),
  see("owner", "personal"),
  share("owner", "personal", "admin", {}, "work"),
  see("owner", "personal-kept"),
  share("owner", "personal-kept", "admin", {}, "work"),
  see("owner", "open"),
  share("owner", "open", "outsider", {}, "work"),
  share("owner", "missing", "outsider", {}, "work"),
  // Changing it.
  access("editor", "open", "selected"),
  access("user", "kept", "space"),
  access("other", "kept", "space"),
  access("other", "closed", "space"),
  access("maker", "missing", "space"),
  access("maker", "gone", "space"),
  access("maker", "grouped", "selected"),
  access("maker", "teamed", "selected"),
  access("maker", "switching", "selected"),
  access("maker", "bare", "selected", { cat: "user" }),
  access("maker", "bare", "selected", {}, { expectedUpdatedAt: "2026-01-01T00:00:00.000Z" }),
  see("maker", "open"),
  access("maker", "open", "selected", { editor: "editor", maker: "user", owner: "user" }, seen),
  see("editor", "open"),
  access("maker", "open", "selected", { editor: "user", user: "user" }, { spaceRole: "user" }),
  access("owner", "open", "space"),
  access("owner", "uses", "space"),
  access("owner", "uses", "space", {}, { spaceRole: "editor" }),
  access("owner", "kept", "selected", { user: "editor", other: "user" }),
  access("owner", "kept", "space", { user: "editor" }, { spaceRole: "user" }),
  access("maker", "bare", "odd"),
];

const order = (as, space, names, expected, name) => ({
  call: "bots/reorder",
  name: `reorder ${as} ${space} ${name ?? `${names}`} ${expected ?? ""}`,
  as,
  headers: at(space),
  input: (world) => ({
    botIds: names.map((name) => world.id(name)),
    ...(expected ? { expectedBotIds: expected.map((name) => world.id(name)) } : {}),
  }),
});
const rows = (...names) => names.map((name) => `row-${name}`);
const ties = (...names) => names.map((name) => `tie-${name}`);
const orders = [
  order("owner", "roster", rows("second", "first", "fourth", "third")),
  order("owner", "roster", rows("first", "second", "third")),
  order("owner", "roster", rows("first", "second", "third", "third")),
  order("owner", "roster", rows("first", "second", "third", "missing")),
  order("maker", "roster", rows("first", "third", "second")),
  order("maker", "roster", rows("first", "second", "third", "fourth")),
  order(
    "owner",
    "roster",
    rows("first", "second", "third", "fourth"),
    rows("first", "second", "third", "fourth"),
  ),
  order(
    "owner",
    "roster",
    rows("first", "second", "third", "fourth"),
    rows("third", "first", "second", "fourth"),
  ),
  order("owner", "roster", rows("first"), rows("third", "first")),
  order("admin", "own", [...ties("three", "one", "two"), "admins"]),
  order("admin", "own", []),
  order("owner", "limit", []),
];

const set = (as, bot, input, extra) => step("update", as, bot, input, extra);
/** The Rust API leaves the computer of a chat that ended to a worker. */
async function retired(world) {
  const { rows } = await world.owner.query(
    `SELECT 1 FROM graphile_worker._private_jobs AS job JOIN "computers" AS computer
      ON job.key = 'computer.member-cleanup:' || computer."id"
        AND job.payload->>'computerId' = computer."id" AND job.payload->>'spaceId' = computer."spaceId"
        AND job.payload->>'userId' = computer."userId" AND job.max_attempts = 20 AND job.run_at <= now()
      WHERE computer."id" = $1 AND computer."scopeKey" = 'retired:' || $1 AND computer."memberBotId" IS NULL`,
    [world.id("computer-member")],
  );
  if (!rows.length) throw new Error("no worker deletes the computer of a chat that ended");
}
const settings = [
  // Who may.
  ...["owner", "maker", "editor", "user", "other"].flatMap((as) => [
    set(as, "uses", { description: `By ${as}` }),
    set(as, "kept", { description: `By ${as}` }),
    set(as, "closed", { description: `By ${as}` }),
    set(as, "personal", { description: `By ${as}` }),
    set(as, "personal", { conversationMode: "private" }),
    set(as, "uses", { conversationMode: "private" }),
    set(as, "kept", { conversationMode: "private", description: "x" }),
  ]),
  ...["missing", "gone", "chatless"].map((bot) => set("maker", bot, { description: "x" })),
  set("maker", "chatless", {}),
  // Each field, alone and together.
  set("maker", "plain", {}),
  set("maker", "plain", { name: " \u202eTurned  name " }),
  set("maker", "plain", { name: "???" }),
  set("maker", "plain", { name: "cmabcdefghijklmnopqrstuvw" }),
  set("maker", "plain", { name: "Name" }),
  set("maker", "plain", { name: " " }),
  set("maker", "plain", { description: "  What it does\u0000 \u202e " }),
  set("maker", "plain", { color: "#112233" }),
  set("maker", "plain", { color: "not a color" }),
  set("maker", "plain", { color: "#445566", expectedColor: "#112233" }),
  set("maker", "plain", { color: "#778899", expectedColor: "#112233" }),
  set("maker", "plain", { expectedColor: "#445566" }),
  set("maker", "plain", { expectedColor: "#000000" }),
  set("maker", "plain", { avatarSet: "matte" }),
  set("maker", "plain", { avatarSet: "birds", expectedAvatarSet: "matte" }),
  set("maker", "plain", { avatarSet: "matte", expectedAvatarSet: "matte" }),
  set("maker", "plain", { avatarSet: "organic" }),
  set("maker", "plain", { avatarSet: "graphic", followDefaultAvatarSet: true }),
  set("maker", "plain", { followDefaultAvatarSet: false }),
  set("editor", "styled", { followDefaultAvatarSet: true }),
  set("owner", "styled", { avatarSet: "organic" }),
  set("editor", "styled", { avatarSet: "birds" }),
  set("other", "later", { avatarSet: "matte" }),
  set("other", "later", { followDefaultAvatarSet: true }),
  set("maker", "plain", { pinned: true }),
  set("maker", "plain", { pinned: true, autoSpeak: true, voiceId: "voice" }),
  set("maker", "plain", { voiceId: null }),
  set("maker", "plain", { memoryScope: "space" }),
  set("maker", "plain", { memoryScope: "bot" }),
  set("maker", "plain", { memoryScope: null }),
  set("maker", "plain", { memoryScope: "odd" }),
  set("maker", "plain", (world) => ({ sectionId: world.id("section") })),
  set("maker", "plain", (world) => ({ sectionId: world.id("section-elsewhere") })),
  set("maker", "plain", { sectionId: null }),
  set("maker", "plain", { speakInInternalMeetings: true, speakInExternalMeetings: false }),
  set("maker", "plain", { teamChatAmbientEnabled: true, teamChatRules: " Be kind\u0000 " }),
  set("maker", "plain", { crossSpaceCommunication: false, dailyCheckIns: false }),
  set("maker", "plain", { fleetManagement: false }),
  set("maker", "plain", { replyMode: "messages" }),
  set("maker", "plain", { replyMode: "chat", name: "Together", description: "", pinned: false }),
  set("maker", "plain", { selfUpdateInstructions: true }),
  // Only while they hold.
  set("maker", "plain", { autoSpeak: false, expectedSettings: { autoSpeak: true } }),
  set("maker", "plain", { autoSpeak: true, expectedSettings: { autoSpeak: true } }),
  set("maker", "plain", { autoSpeak: true, expectedSettings: { voiceId: null, modelId: null } }),
  set("maker", "plain", { expectedSettings: {} }),
  set("maker", "plain", { expectedSettings: { voiceId: "voice" } }),
  set("maker", "plain", { expectedSettings: { voiceId: "voice" }, expectedColor: "#445566" }),
  // What it is told.
  set("maker", "plain", { instructions: " Next " }),
  set("maker", "plain", { instructions: "Next" }),
  set("maker", "plain", { instructions: "After", expectedInstructions: "Now" }),
  set("maker", "plain", { instructions: "After", expectedInstructions: "Next" }),
  set("maker", "plain", { expectedInstructions: "Now" }),
  set("maker", "plain", { instructions: "" }),
  set("maker", "long", { instructions: "One more" }),
  set("maker", "broken", { instructions: "Any" }),
  set("maker", "broken", { description: "Any" }),
  // The tools turned off.
  set("maker", "tools", { disabledBuiltinTools: ["bash"] }),
  set("maker", "tools", {
    disabledBuiltinTools: ["skill_create", "bash", " bash ", "skill_manage"],
  }),
  set("maker", "tools", {
    disabledBuiltinTools: ["bash"],
    expectedDisabledBuiltinTools: ["bash", "skill_update"],
  }),
  set("maker", "tools", { disabledBuiltinTools: [], expectedDisabledBuiltinTools: ["edit"] }),
  set("maker", "tools", { disabledBuiltinTools: ["later_one", "edit"] }),
  set("maker", "tools", { disabledBuiltinTools: ["bash"], expectedDisabledBuiltinTools: ["edit"] }),
  set("maker", "tools", {
    disabledBuiltinTools: [],
    expectedDisabledBuiltinTools: ["bash", "later_one"],
  }),
  set("maker", "tools", { expectedDisabledBuiltinTools: [] }),
  // Whether the member hears from it.
  ...["heard", "quiet", "private", "private-new", "uses", "closed", "chatless"].flatMap((bot) =>
    ["user", "maker"].flatMap((as) =>
      [true, false, false, true].map((notifyOnFinish) => set(as, bot, { notifyOnFinish })),
    ),
  ),
  set("maker", "heard", { notifyOnFinish: false, description: "Quiet" }),
  set("maker", "heard", { notifyOnFinish: false, name: "Quieter" }),
  set("maker", "private-new", { notifyOnFinish: false, name: "Alone" }),
  set("user", "heard", { notifyOnFinish: false, description: "Heard" }),
  // Who sees its chats.
  ...["busy", "asking", "taught", "switching", "in-group", "to-private"].map((bot) =>
    set("maker", bot, { conversationMode: "private" }),
  ),
  set("maker", "asked", { conversationMode: "shared" }),
  set(
    "owner",
    "to-shared",
    { conversationMode: "shared", notifyOnFinish: false },
    { after: retired },
  ),
  set("maker", "to-shared", { conversationMode: "private", notifyOnFinish: false, name: "Back" }),
  set("maker", "to-private", { conversationMode: "shared" }),
  set("maker", "plain", { conversationMode: "shared" }),
  set("maker", "plain", { conversationMode: "odd" }),
];

const again = (as, bot, version, extra) =>
  step(
    "restoreInstructions",
    as,
    bot,
    (world) => ({ versionId: world.history[version]?.id ?? `v${version}`, ...extra }),
    { name: `restoreInstructions ${as} ${bot} ${version} ${JSON.stringify(extra)}` },
  );
const restores = [
  set("maker", "plain", { instructions: "Now" }),
  again("user", "kept", 0, { expectedInstructions: "" }),
  again("maker", "missing", 0, { expectedInstructions: "" }),
  again("maker", "chatless", 0, { expectedInstructions: "" }),
  again("maker", "plain", 0, { expectedInstructions: "Then" }),
  again("maker", "plain", 0, { expectedInstructions: "Now", undo: true }),
  again("maker", "plain", 0, { expectedInstructions: "Now" }),
  again("maker", "plain", 0, { expectedInstructions: "Newest" }),
  again("maker", "plain", 2, { expectedInstructions: "Newest" }),
  again("maker", "plain", 9, { expectedInstructions: "Newest" }),
  again("maker", "long", 0, { expectedInstructions: "One more", undo: true }),
  again("maker", "long", 0, { expectedInstructions: "One more" }),
  again("maker", "broken", 0, { expectedInstructions: "" }),
];

export const steps = [...accesses, ...orders, ...settings, ...restores];
export const tables = [
  ...["bots", "threads", "bot_members", "space_members", "audit_events"],
  ...["messaging_link_codes", "messaging_identities", "meeting_calendar_connections"],
];
const HELD = `SELECT 1 FROM "bots" WHERE "bots"."id" = said."botId" AND "bots"."spaceId" LIKE $1`;
/** The TypeScript API deletes a computer itself that nobody has any more. */
export const queries = {
  computers: `SELECT to_jsonb(computer) AS row FROM "computers" AS computer
    WHERE computer."spaceId" LIKE $1 AND computer."scopeKey" NOT LIKE 'retired:%'`,
  events: `SELECT to_jsonb(said) - 'id' AS row FROM "events" AS said WHERE EXISTS (${HELD})`,
  reads: `SELECT to_jsonb(state) AS row FROM "thread_reads" AS state WHERE state."userId" LIKE $1`,
  rules: `SELECT to_jsonb(rule) AS row FROM "meeting_calendar_rules" AS rule WHERE rule."connectionId" LIKE $1`,
  bookings: `SELECT to_jsonb(booked) AS row FROM "meeting_calendar_bookings" AS booked WHERE booked."connectionId" LIKE $1`,
  jobs: `SELECT jsonb_build_object('task', task.identifier, 'key', job.key, 'payload', job.payload::jsonb - '__rakazoLog',
      'attempts', job.max_attempts, 'queued', job.job_queue_id IS NOT NULL) AS row
    FROM graphile_worker._private_jobs AS job
    JOIN graphile_worker._private_tasks AS task ON task.id = job.task_id
    WHERE job.payload::text LIKE '%' || $1 AND task.identifier <> 'computer.member-cleanup'`,
};
