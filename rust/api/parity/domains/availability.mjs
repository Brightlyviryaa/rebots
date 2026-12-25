export async function seed(world) {
  // Ann's Spaces: home, paused and away. Bob's: home and second.
  await world.space("second", "org", ["ann", "bob"]);
  await world.space("leaving", "org", ["ann"], { deletingAt: new Date() });
  const own = (id, person = "ann", space = "home") => ({
    id: world.id(id),
    name: id,
    spaceId: space && world.id(space),
    userId: person && world.id(person),
  });
  const secret = (id, person = "ann") =>
    world.insert("secrets", {
      ...{ id: world.id(id), userId: world.id(person) },
      spaceId: world.id("home"),
      kind: "mcp",
      ciphertext: "none",
    });
  const install = (id, extra = {}) =>
    world.insert("capability_installs", { ...own(id), kind: "plugin", source: id, ...extra });
  const server = (id, extra = {}) =>
    world.insert("mcp_servers", {
      ...own(id),
      slug: id,
      transport: "http",
      updatedAt: new Date(),
      ...extra,
    });
  const skill = (id, extra = {}) =>
    world.insert("agent_skills", {
      ...own(id),
      description: id,
      content: id,
      updatedAt: new Date(),
      ...extra,
    });
  for (const id of ["secret-server", "secret-account", "secret-plugin"]) await secret(id);
  await secret("secret-bob", "bob");

  await skill("notes");
  await skill("NOTES", { id: world.id("notes-away"), ...{ spaceId: world.id("away") } });
  await skill("half_done");
  await skill("halfXdone", { spaceId: world.id("second") });
  await skill("everywhere", { allSpaces: true });
  await skill("builtin", { source: "plugin" });
  await skill("bobs", own("bobs", "bob"));
  await skill("elsewhere", { spaceId: world.id("away") });
  await skill("reaching", { spaceId: world.id("away") });
  await world.insert("agent_skill_spaces", {
    skillId: world.id("reaching"),
    spaceId: world.id("home"),
    userId: world.id("ann"),
  });

  await server("tracker", { secretId: world.id("secret-server") });
  await server("tracker-work", {
    accountOfId: world.id("tracker"),
    secretId: world.id("secret-account"),
  });
  await server("borrowed", { secretId: world.id("secret-bob") });
  await server("clash");
  await server("clash-org", {
    slug: "clash",
    spaceId: null,
    userId: null,
    organizationId: world.id("org"),
  });
  await server("shared", {
    spaceId: null,
    userId: null,
    organizationId: world.id("org"),
    organizationWide: true,
  });
  await server("limited", {
    spaceId: null,
    userId: null,
    organizationId: world.id("org"),
    organizationWide: false,
  });
  await server("foreign", {
    spaceId: null,
    userId: null,
    organizationId: world.id("other"),
    organizationWide: true,
  });
  await world.insert("organization_mcp_server_spaces", {
    serverId: world.id("limited"),
    spaceId: world.id("second"),
  });

  await install("plugin", { secretId: world.id("secret-plugin") });
  await install("source", { kind: "graphql", allSpaces: true });
  await install("hidden", { kind: "skill" });
  await skill("plugin-skill", { source: "plugin", installId: world.id("plugin") });
  await server("plugin-server", { installId: world.id("plugin") });
  await install("blocked");
  await skill("taken", { source: "plugin", installId: world.id("blocked") });
  await skill("Taken", { id: world.id("taken-away"), spaceId: world.id("away") });
}

const items = { call: "availability/items", as: "ann" };
const set = (name, kind, id, spaces, extra = {}) => ({
  call: "availability/set",
  name,
  as: "ann",
  input: (world) => ({
    kind,
    id: world.id(id),
    allSpaces: spaces === "all",
    spaceIds: (spaces === "all" ? ["home"] : spaces).map((space) => world.id(space)),
  }),
  ...extra,
});
/**
 * Node reads where items are placed in no order, so in that of the table where it is small. Which
 * Space comes first decides where an item moves.
 */
const inOrder = async (world) => {
  for (const table of ["agent_skill_spaces", "capability_install_spaces", "mcp_server_spaces"])
    await world.owner.query(`CLUSTER "${table}" USING "${table}_pkey"`);
};
const choose = (name, space, chosen, extra = {}) => ({
  call: "availability/chooseForSpace",
  name,
  as: "ann",
  input: (world) => ({
    spaceId: world.id(space),
    items: chosen.map(([kind, id]) => ({ kind, id: world.id(id) })),
  }),
  ...extra,
});

const calls = [
  items,
  { ...items, name: "bob's", as: "bob" },
  { ...items, name: "signed out", as: undefined },
  set("a skill in more Spaces", "skill", "everywhere", ["second", "home", "second"]),
  set("a skill moves", "skill", "everywhere", ["paused", "second"]),
  set("a skill that left this Space", "skill", "everywhere", ["home"]),
  set("a taken name", "skill", "notes", ["home", "away"]),
  set("a taken name everywhere", "skill", "notes", "all"),
  set("a name with a pattern sign", "skill", "half_done", ["home", "second"]),
  set("a skill from elsewhere, here", "skill", "reaching", "all"),
  set("a skill from elsewhere, not here", "skill", "elsewhere", ["home"]),
  set("a plugin's skill", "skill", "builtin", ["home"]),
  set("another's skill", "skill", "bobs", ["home"]),
  set("a missing skill", "skill", "missing", ["home"]),
  set("no Space", "skill", "notes", []),
  set("a Space of others", "skill", "notes", ["home", "private"]),
  set("a Space being deleted", "skill", "notes", ["leaving"]),
  set("a server with an account", "mcpServer", "tracker", ["second", "home"]),
  set("an account alone", "mcpServer", "tracker-work", ["home"]),
  set("a server back to one Space", "mcpServer", "tracker", ["home"]),
  set("a server everywhere", "mcpServer", "tracker", "all"),
  set("another's secret", "mcpServer", "borrowed", "all"),
  set("a name the organization uses", "mcpServer", "clash", ["home", "second"]),
  set("a name the organization uses, moved away", "mcpServer", "clash", ["away"]),
  set("a plugin's server", "mcpServer", "plugin-server", ["home"]),
  set("a missing server", "mcpServer", "missing", ["home"]),
  set("a shared server, limited", "mcpServer", "shared", ["second", "home", "second"]),
  set("a shared server, nowhere", "mcpServer", "limited", []),
  set("a shared server, everywhere", "mcpServer", "limited", "all"),
  set("a shared server, in a missing Space", "mcpServer", "shared", ["private"]),
  set("a shared server, by a member", "mcpServer", "shared", ["home"], { as: "bob" }),
  set("another organization's server", "mcpServer", "foreign", ["home"]),
  set("another organization's server, as its owner", "mcpServer", "foreign", ["away"], {
    as: "cat",
  }),
  set("a plugin", "install", "plugin", ["home", "second"]),
  set("a plugin moves", "install", "plugin", ["second"]),
  set("a plugin with a taken name", "install", "blocked", "all"),
  set("a source", "install", "source", ["second", "home"]),
  { ...items, name: "after the changes" },
  choose("some items", "second", [
    ["skill", "notes"],
    ["install", "plugin"],
    ["skill", "missing"],
  ]),
  choose("nothing", "home", []),
  choose("a taken name", "away", [["skill", "notes"]]),
  choose("a Space of others", "private", []),
  choose("a missing Space", "missing", []),
  choose("not a member's", "paused", [], { as: "bob" }),
  { ...items, name: "after choosing" },
  { ...set("an unknown kind", "bot", "notes", ["home"]) },
];
export const steps = calls.map((step) => ({ before: inOrder, ...step }));

export const tables = [
  "agent_skills",
  "agent_skill_spaces",
  "mcp_servers",
  "mcp_server_spaces",
  "organization_mcp_server_spaces",
  "capability_installs",
  "capability_install_spaces",
  "secrets",
];
