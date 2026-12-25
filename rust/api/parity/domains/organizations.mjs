import { ago, DAY, NOW } from "../world.mjs";

const OF = "organizations";
const at = (call, as, input, extra = {}) => ({
  call: `${OF}/${call}`,
  name: `${call} ${as} ${JSON.stringify(input) ?? ""}`,
  as,
  input: (world) => {
    const given = { ...input };
    for (const key of ["organizationId", "userId", "invitationId"])
      if (given[key]) given[key] = world.id(given[key]);
    return input && given;
  },
  ...extra,
});
const sql =
  (text, ...names) =>
  (world) =>
    world.owner.query(
      text,
      names.map((name) => world.id(name)),
    );

async function outsider(world, name, email = {}) {
  await world.person(name, email);
  await world.organization(`${name}s`, { [name]: "owner" });
  await world.space(`${name}-home`, `${name}s`, [name], { isDefault: true });
  await world.session(name, name, `${name}s`);
}

const invite = (world, name, person, extra = {}) =>
  world.insert("invitation", {
    id: world.id(name),
    organizationId: world.id("org"),
    email: `${world.id(person)}@example.com`,
    role: "member",
    status: "pending",
    expiresAt: new Date(NOW + DAY),
    createdAt: ago(1),
    inviterId: world.id("ann"),
    ...extra,
  });

export async function seed(world) {
  const join = (person, organization, role) =>
    world.insert("member", {
      id: world.id(`${organization}-${person}`),
      organizationId: world.id(organization),
      userId: world.id(person),
      role,
      createdAt: ago(1),
    });
  const place = (person, space, organization, role = "member") =>
    world.insert("space_members", {
      id: world.id(`${space}-${person}`),
      spaceId: world.id(space),
      organizationId: world.id(organization),
      userId: world.id(person),
      role,
      createdAt: ago(1),
    });
  await world.owner.query(
    `UPDATE "space_members" SET "role" = 'owner' WHERE "userId" = $1 AND "organizationId" = $2`,
    [world.id("ann"), world.id("org")],
  );
  for (const person of ["dan", "eve", "fay", "hal"]) await outsider(world, person);
  await outsider(world, "ivy", { emailVerified: false });
  // An admin with several roles, and a guest of one Space.
  await outsider(world, "adm");
  await join("adm", "org", "member,admin");
  await world.owner.query(`DELETE FROM "space_members" WHERE "id" LIKE 'default-space-member:%'`);
  await place("adm", "home", "org");
  await world.session("adm-org", "adm", "org");
  await outsider(world, "gus");
  await join("gus", "org", "guest");
  await world.owner.query(`DELETE FROM "space_members" WHERE "id" LIKE 'default-space-member:%'`);
  await world.space("shared", "org", ["ann", "gus"], {
    enrollOrganizationMembers: true,
    createdAt: ago(1),
  });
  await world.space("shared-paused", "org", ["ann"], {
    enrollOrganizationMembers: true,
    pausedAt: ago(1),
  });
  await world.session("gus-org", "gus", "org");

  // Someone who did nothing in the organization made when they signed up.
  await world.person("pat");
  const slug = `user-${world.id("pat").slice(0, 12)}`;
  await world.insert("organization", {
    id: world.id("pats"),
    name: "Personal",
    slug,
    createdAt: ago(3),
  });
  await join("pat", "pats", "owner");
  await world.space("pats", "pats", ["pat"], { isDefault: true });
  await world.organization("work", { pat: "admin", cat: "owner" });
  await world.space("work", "work", ["pat"], { isDefault: true });
  await world.session("pat", "pat", "work");
  await world.session("pat-own", "pat", "pats");

  await invite(world, "for-dan", "dan");
  await invite(world, "for-eve", "eve", { role: "admin,member", createdAt: ago(2) });
  await invite(world, "for-fay", "fay", { role: null });
  await invite(world, "for-gus", "gus", { role: "admin" });
  await invite(world, "for-bob", "bob");
  await invite(world, "for-ivy", "ivy");
  await invite(world, "by-adm", "someone", { inviterId: world.id("adm") });
  await invite(world, "late", "hal", { expiresAt: ago(1) });
  await invite(world, "cancelled", "hal", { status: "canceled" });
  await invite(world, "unwanted", "hal");

  // What members connected and used.
  const connection = (name, person, provider, extra = {}) =>
    world.insert("connections", {
      id: world.id(name),
      spaceId: person && world.id("home"),
      userId: person && world.id(person),
      connectorId: "composio",
      provider,
      displayName: name,
      status: "connected",
      updatedAt: ago(1),
      ...extra,
    });
  await connection("mail-ann", "ann", "GMail");
  await connection("mail-bob", "bob", "google mail");
  await connection("odd", "bob", "<script>");
  await connection("off", "bob", "slack", { status: "pending" });
  await connection("ours", null, "slack", { organizationId: world.id("org") });
  const server = (name, extra = {}) =>
    world.insert("mcp_servers", {
      id: world.id(name),
      slug: name,
      name,
      transport: "http",
      updatedAt: ago(1),
      ...extra,
    });
  await server("own", { spaceId: world.id("home"), userId: world.id("bob") });
  await server("team", { organizationId: world.id("org") });
  await server("unused", { organizationId: world.id("org"), enabled: false });
  await world.insert("capability_installs", {
    id: world.id("install"),
    spaceId: world.id("home"),
    userId: world.id("ann"),
    kind: "mcp",
    name: "Plugin",
    source: "x",
  });

  let number = 0;
  const used = (person, tokens, costUsd, costSource, extra = {}) =>
    world.insert("usage_records", {
      id: world.id(`org-usage-${number++}`),
      spaceId: world.id("home"),
      userId: world.id(person),
      provider: "p",
      model: "m",
      totalTokens: tokens,
      costUsd,
      costSource,
      fundingSource: "customer",
      createdAt: new Date(NOW),
      ...extra,
    });
  await used("ann", 100, 0.5, "provider-reported");
  await used("ann", null, 0.25, "free-endpoint");
  await used("ann", 7, 0.125, null);
  await used("bob", 9, null, "estimated");
  await used("bob", 9, 4, "estimated", { fundingSource: "hosted" });
  await used("bob", 9, 4, "estimated", { createdAt: ago(40) });
  await world.insert("model_credit_accounts", {
    organizationId: world.id("org"),
    updatedAt: ago(1),
  });
  const charged = (person, micros, extra = {}) =>
    world.insert("model_credit_entries", {
      id: world.id(`credit-${number++}`),
      organizationId: world.id("org"),
      source: world.id(`call:${number}`),
      callId: world.id(`call-${number}`),
      userId: person && world.id(person),
      amountMicros: micros,
      createdAt: new Date(NOW),
      ...extra,
    });
  await charged("ann", -1_250_000);
  await charged("ann", -1, { pending: true });
  await charged("bob", -3);
  await charged(null, -5);
  await charged("bob", 9_000_000, { callId: null });
  await charged("bob", -7, { createdAt: ago(40) });
}

const EVERYONE = ["ann", "bob", "cat", "adm", "adm-org", "gus", "gus-org", "pat", "pat-own", "dan"];
const lists = (note) =>
  EVERYONE.map((as) => ({ ...at("list", as), name: `list ${as} ${note}`, input: undefined }));
const members = (as) => at("members/list", as, { organizationId: "org" });
const POLICIES = [
  "allowGuests",
  "allowPersonalMcp",
  "allowCustomApis",
  "allowPersonalPlugins",
  "allowPersonalModels",
  "allowNeverAsk",
  "allowPermanentApprovals",
];
const role = (as, userId, role) =>
  at("members/setRole", as, { organizationId: "org", userId, role });
const budget = (as, userId, budgetCents) =>
  at("members/setBudget", as, { organizationId: "org", userId, budgetCents });
const domain = (as, call, domain) =>
  at(`members/${call}AllowedDomain`, as, { organizationId: "org", domain });
const preview = (as, invitationId) => at("invitations/preview", as, { invitationId });
const accept = (as, invitationId, extra) => at("invitations/accept", as, { invitationId }, extra);
/** Signs in where the last answer named, to read there what the other API wrote. */
const enter = (as, name, key) => async (world) => {
  await world.insert("session", {
    id: world.id(`session-${name}`),
    token: world.id(name),
    userId: world.id(as),
    activeOrganizationId: world.saved[key],
    expiresAt: new Date(NOW + 7 * DAY - 60_000),
    updatedAt: new Date(),
  });
};
const chat =
  (name, extra, state = {}) =>
  async (world) => {
    await world.thread(name, "chatty", { ...extra(world) });
    await world.insert("thread_reads", {
      threadId: world.id(name),
      userId: world.id("ann"),
      spaceId: world.id("home"),
      unread: true,
      ...state,
    });
  };

export const steps = [
  ...lists("at first"),
  ...["ann", "adm-org", "bob", "gus-org", "adm", "cat"].map((as) => ({
    ...at("integrations", as),
    input: undefined,
  })),
  { ...at("list", null), input: undefined },
  {
    ...at("list", "ann"),
    name: "list with an unread chat",
    input: undefined,
    before: async (world) => {
      await world.bot("chatty", "bob");
      await world.bot("quiet", "bob", "home", { access: "selected" });
      await world.bot("own-chats", "bob", "home", { conversationMode: "private" });
      await chat("snoozed", () => ({}), { snoozedUntil: new Date(NOW + DAY) })(world);
    },
  },
  {
    ...at("list", "ann"),
    name: "list with another's private chat",
    input: undefined,
    before: chat("private", (world) => ({
      botId: null,
      memberBotId: world.id("own-chats"),
      memberUserId: world.id("ann"),
    })),
  },
  {
    ...at("list", "ann"),
    name: "list once a private bot is shared",
    input: undefined,
    before: sql(`UPDATE "bots" SET "conversationMode" = 'shared' WHERE "id" = $1`, "own-chats"),
  },
  {
    ...at("list", "ann"),
    name: "list once the chat wakes",
    input: undefined,
    before: sql(`UPDATE "thread_reads" SET "snoozedUntil" = NULL WHERE "threadId" = $1`, "snoozed"),
  },
  {
    ...at("list", "ann"),
    name: "list once the bot is archived",
    input: undefined,
    before: sql(`UPDATE "bots" SET "archivedAt" = now() WHERE "id" = $1`, "chatty"),
  },
  {
    ...at("list", "ann"),
    name: "list with an unread group",
    input: undefined,
    before: async (world) => {
      await world.insert("chat_groups", {
        id: world.id("group"),
        spaceId: world.id("home"),
        userId: world.id("bob"),
        name: "Group",
        updatedAt: new Date(),
      });
      for (const bot of ["quiet", "own-chats"])
        await world.insert("chat_group_members", {
          id: world.id(`group-${bot}`),
          groupId: world.id("group"),
          botId: world.id(bot),
        });
      await chat("grouped", (own) => ({ botId: null, groupId: own.id("group") }))(world);
    },
  },
  {
    ...at("list", "pat"),
    name: "list once the first organization is used",
    input: undefined,
    before: (world) => world.bot("pats-bot", "pat", "pats"),
  },

  ...["ann", "bob", "adm-org", "gus-org", "cat", "dan"].map(members),
  at("members/list", "ann", { organizationId: "other" }),
  at("members/list", "ann", { organizationId: "missing" }),

  ...POLICIES.flatMap((key, index) => {
    const set = (as, allowed) => at("setPolicy", as, { organizationId: "org", key, allowed });
    return index < 4
      ? [set("ann", false), set("ann", false), set("adm", true)]
      : [set("adm", false), set("bob", true)];
  }),
  at("setPolicy", "cat", { organizationId: "org", key: "allowGuests", allowed: false }),
  at("setPolicy", "gus", { organizationId: "org", key: "allowGuests", allowed: false }),
  at("setPolicy", "ann", { organizationId: "org", key: "name", allowed: false }),

  budget("ann", "bob", 2_500),
  budget("ann", "ann", 0),
  budget("ann", "gus", 5),
  budget("ann", "missing", 5),
  budget("ann", "bob", 1.5),
  budget("ann", "bob", -1),
  budget("adm", "bob", null),
  budget("adm", "adm", 5),
  budget("adm", "ann", 5),
  budget("bob", "bob", 5),
  budget("cat", "bob", 5),
  budget("adm", "bob", 700),

  ...["", "example", "https://example.com", "*.example.com", "messaging.invalid"].map((given) =>
    domain("ann", "add", given),
  ),
  domain("ann", "add", " @Example.COM "),
  domain("adm", "add", "example.com"),
  domain("adm", "add", "b.example"),
  domain("bob", "add", "c.example"),
  domain("cat", "add", "c.example"),
  {
    ...domain("ann", "add", "c.example"),
    name: "a domain too many",
    before: sql(
      `UPDATE "organization" SET "allowedDomains" = array_append(
        ARRAY(SELECT 'd' || n || '.example' FROM generate_series(1, 18) AS n) || '{example.com}'::text[], 'Odd Value') WHERE "id" = $1`,
      "org",
    ),
  },
  domain("ann", "remove", "Odd Value"),
  {
    ...domain("ann", "remove", " Odd Value "),
    name: "a stored value that is no domain",
    before: sql(
      `UPDATE "organization" SET "allowedDomains" = '{example.com,odd value}' WHERE "id" = $1`,
      "org",
    ),
  },
  domain("adm", "remove", "nothing.example"),
  members("adm"),

  ...["dan", "eve", "gus", "bob", "ivy", "ann"].map((as) => preview(as, `for-${as}`)),
  preview("dan", "for-eve"),
  ...["late", "cancelled", "unwanted", "missing"].map((id) => preview("hal", id)),
  {
    ...preview("dan", "for-dan"),
    name: "preview from another domain",
    before: sql(
      `UPDATE "organization" SET "allowedDomains" = '{b.example}' WHERE "id" = $1`,
      "org",
    ),
  },
  accept("dan", "for-dan", { name: "accept from another domain" }),
  {
    ...domain("ann", "remove", "b.example"),
    name: "the last domain goes",
  },

  accept("dan", "for-eve"),
  accept("hal", "late"),
  accept("bob", "for-bob"),
  accept("dan", "for-dan", {
    save: (world, answer) => {
      world.saved.landed = answer.spaceId;
    },
  }),
  accept("dan", "for-dan", { name: "accept again" }),
  {
    call: "memory/list",
    as: "dan-new",
    input: {},
    crossed: true,
    before: enter("dan", "dan-new", "landed"),
  },
  accept("eve", "for-eve"),
  {
    ...accept("gus", "for-gus"),
    name: "a guest whose Space is going",
    before: sql(`UPDATE "spaces" SET "deletingAt" = now() WHERE "id" = $1`, "shared"),
  },
  {
    ...accept("gus", "for-gus"),
    name: "a guest who joins",
    before: sql(`UPDATE "spaces" SET "deletingAt" = NULL WHERE "id" = $1`, "shared"),
  },
  {
    ...accept("fay", "for-fay"),
    name: "too many Spaces",
    before: async (world) => {
      for (let index = 0; index < 31; index += 1)
        await world.space(`full-${index}`, "org", [], { enrollOrganizationMembers: true });
    },
  },
  {
    ...accept("fay", "for-fay"),
    name: "a guest with no Space left",
    before: async (world) => {
      await world.insert("member", {
        id: world.id("org-fay"),
        organizationId: world.id("org"),
        userId: world.id("fay"),
        role: "guest",
        createdAt: ago(1),
      });
      await world.owner.query(
        `DELETE FROM "space_members" WHERE "id" LIKE 'default-space-member:%'`,
      );
      await world.insert("space_members", {
        id: world.id("full-0-fay"),
        spaceId: world.id("full-0"),
        organizationId: world.id("org"),
        userId: world.id("fay"),
        createdAt: ago(1),
      });
    },
  },
  {
    ...accept("hal", "unwanted"),
    name: "an account that is being deleted",
    before: sql(`UPDATE "user" SET "accountTeardownStarted" = true WHERE "id" = $1`, "hal"),
  },

  role("ann", "bob", "admin"),
  role("ann", "bob", "admin"),
  role("ann", "ann", "member"),
  role("adm", "ann", "member"),
  role("ann", "adm", "member"),
  role("adm", "bob", "member"),
  role("bob", "bob", "member"),
  role("ann", "missing", "admin"),
  role("ann", "bob", "owner"),
  role("cat", "bob", "admin"),

  at("invitations/cancel", "bob", { organizationId: "org", invitationId: "for-ivy" }),
  at("invitations/cancel", "ann", { organizationId: "org", invitationId: "for-ivy" }),
  at("invitations/cancel", "ann", { organizationId: "org", invitationId: "for-ivy" }),
  at("invitations/cancel", "ann", { organizationId: "org", invitationId: "missing" }),
  at("invitations/cancel", "ann", { organizationId: "dans", invitationId: "for-ivy" }),

  at("rename", "ann", { organizationId: "org", name: "  Rakazo \u202eteam  " }),
  at("rename", "adm", { organizationId: "org", name: "No" }),
  at("rename", "cat", { organizationId: "org", name: "No" }),
  ...[
    "",
    "!!!",
    "cm4x1y2z3a4b5c6d7e8f9g0h1",
    "aB3dE5fG7hJ9kL1mN3pQ5r",
    "x".repeat(61),
    "7",
    "日本",
  ].map((name) => at("rename", "ann", { organizationId: "org", name })),

  at("create", "ivy", { name: "__opaque__" }),
  at(
    "create",
    "ivy",
    { name: " New \u202eplace " },
    {
      save: (world, answer) => {
        world.saved.made = answer.id;
      },
    },
  ),
  {
    call: "memory/list",
    as: "ivy-new",
    input: {},
    crossed: true,
    before: enter("ivy", "ivy-new", "made"),
  },
  { ...at("list", "ivy"), input: undefined },
  {
    ...at("create", "ivy", { name: "One too many" }),
    before: async (world) => {
      for (let index = 0; index < 8; index += 1) {
        await world.organization(`ivy-${index}`, { ivy: "owner" });
        await world.space(`ivy-${index}`, `ivy-${index}`, ["ivy"], { isDefault: true });
      }
    },
  },
  at("create", "hal", { name: "Too late" }),
  { ...at("members/setRole", "ann", { organizationId: 5 }), input: { organizationId: 5 } },
  { ...at("rename", "ann"), name: "rename nothing", input: undefined },

  members("ann"),
  ...lists("at last").map((step) => ({ ...step, crossed: true })),
];

export const tables = [
  "member",
  "space_members",
  "spaces",
  "invitation",
  "audit_events",
  "security_events",
  "memory_documents",
  "notification_preferences",
];
