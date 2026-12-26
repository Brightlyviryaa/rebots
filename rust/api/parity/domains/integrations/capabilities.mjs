// What members installed, the tool servers offered to them, and removing an install.
import { text } from "../../blocks.mjs";
import * as shared from "../../chats.mjs";
import { assign, install, ofOrganization, secret, server, within } from "../../integrations.mjs";
import { ago } from "../../world.mjs";

const { bot, chats, run, said } = shared;
const card = (world, name, status = "pending") => ({
  ...{ kind: "mcp_approval", serverId: world.id(name), serverName: name, status },
  transport: "streamable_http",
});
const ALL = {
  asked: (_, world) => ({
    messages: [
      said("ann", text("Hi")),
      bot([card(world, "one"), card(world, "two", "connected")], { run: "run" }),
      bot(card(world, "shared one", "connected")),
      bot(card(world, "beside")),
    ],
    runs: { run: run("completed", { source: 0 }) },
  }),
  secret: (_, world) => ({
    messages: [bot([card(world, "two"), card(world, "shared one")])],
    sealed: ["messages"],
    member: "bob",
  }),
};
const home = chats({ space: "home", owner: "ann", all: ALL });

export async function seed(world) {
  await world.space("second", "org", ["ann", "bob"]);
  const org = ofOrganization(world);
  const held = async (name, extra) => ({ secretId: await secret(world, name, "x", extra) });
  await install(world, "plain", { version: "1.0.0", digest: "sha256:a", config: { parts: [] } });
  await install(world, "a list", { kind: "api", config: "[]" });
  await install(world, "no config", { kind: "skill", config: "null", secretId: "" });
  await install(world, "with a secret", { kind: "api", ...(await held("own")) });
  await install(world, "with one of nowhere", {
    ...{ kind: "graphql", ...(await held("nowhere", { spaceId: null })) },
  });
  await install(world, "with one elsewhere", {
    ...(await held("elsewhere", { spaceId: world.id("second") })),
  });
  await install(world, "with one of bob", await held("bobs", { userId: world.id("bob") }));
  await install(world, "sharing one", await held("both"));
  await install(world, "sharing it too", { secretId: world.id("both") });
  await install(world, "everywhere", { spaceId: world.id("second"), allSpaces: true });
  await install(world, "in second", { spaceId: world.id("second") });
  await install(world, "reaching", { spaceId: world.id("second") });
  for (const [name, space] of [
    ["plain", "paused"],
    ["plain", "second"],
    ["reaching", "home"],
  ])
    await world.insert("capability_install_spaces", {
      ...{ installId: world.id(name), spaceId: world.id(space), userId: world.id("ann") },
    });
  await install(world, "of bob", { userId: world.id("bob") });
  await install(world, "shared", { ...org, kind: "plugin", ...(await held("orgs", org)) });
  await install(world, "shared too", org);
  await install(world, "foreign", ofOrganization(world, "other"));

  await install(world, "plugin", { kind: "plugin", ...(await held("plugins")) });
  await server(world, "one", { installId: world.id("plugin"), holds: { secret: "s" } });
  await server(world, "two", { installId: world.id("plugin") });
  await server(world, "beside", { holds: { secret: "s" } });
  await server(world, "account", { accountOfId: world.id("one") });
  await install(world, "without servers", { kind: "plugin" });
  await install(world, "of one kind", {});
  await server(world, "kept", { installId: world.id("of one kind") });
  await server(world, "shared one", {
    ...org,
    installId: world.id("shared"),
    holds: "x",
    owner: org,
  });
  for (const [name, of, extra] of [
    ["notes", "plugin"],
    ["shared notes", "shared", { ...org }],
    ["kept notes", "of one kind"],
    ["own notes"],
  ])
    await world.insert("agent_skills", {
      ...{ id: world.id(name), name, description: name, content: name, updatedAt: ago(1) },
      ...{ spaceId: world.id("home"), userId: world.id("ann") },
      ...(of && { installId: world.id(of), source: "plugin" }),
      ...extra,
    });

  const sealed = await home.seed(world);
  await assign(world, home.named("asked"), "two");
  await assign(world, home.named("asked"), "shared one");
  await world.seal(sealed);
}

// Rows that no order was asked for come as they lie in the table.
const list = (as, extra = {}) => ({
  ...{ call: "capabilities/list", name: `list ${as} ${extra.name ?? ""}`, as },
  ...(extra.headers && { headers: extra.headers }),
  ...(extra.before && { before: extra.before }),
  ...(extra.drawn && { drawn: extra.drawn }),
  unordered: true,
});
const remove = (as, name, extra = {}) => ({
  call: "capabilities/remove",
  name: `remove ${as} ${name} ${extra.name ?? ""}`,
  as,
  input: (world) => ({ id: world.id(name) }),
  ...(extra.headers && { headers: extra.headers }),
});
const presets = (as) => ({ call: "capabilities/sourcePresets", name: `presets ${as}`, as });

export const steps = [
  ...["ann", "bob", "cat"].map((as) => list(as)),
  list("ann", { headers: within("second"), name: "second" }),
  list("ann", { headers: within("away"), name: "away" }),
  presets("ann"),
  presets("cat"),
  remove("ann", "missing"),
  remove("bob", "plain"),
  remove("ann", "of bob"),
  remove("ann", "in second"),
  remove("ann", "foreign"),
  remove("bob", "shared"),
  remove("ann", "plain"),
  remove("ann", "plain", { name: "again" }),
  remove("ann", "no config"),
  remove("ann", "with a secret"),
  remove("ann", "with one of nowhere"),
  remove("ann", "with one elsewhere"),
  remove("ann", "with one of bob"),
  remove("ann", "sharing one"),
  remove("ann", "sharing it too"),
  remove("ann", "plugin"),
  remove("ann", "without servers"),
  remove("ann", "of one kind"),
  remove("ann", "shared"),
  remove("ann", "shared too"),
  remove("ann", "reaching"),
  remove("ann", "in second", { headers: within("second"), name: "there" }),
  remove("ann", "everywhere"),
  list("ann", { name: "at the end" }),
  list("ann", {
    ...{ name: "one of another kind" },
    before: (world) => install(world, "odd kind", { kind: "later" }),
    // Which place it has in the list is by chance.
    drawn: /\d+(?=\.kind: )/g,
  }),
];
export const tables = [
  ...["capability_installs", "mcp_servers", "bot_mcp_servers", "secrets", "agent_skills"],
  ...["audit_events", "security_events"],
];
export const { queries, requests } = shared;
