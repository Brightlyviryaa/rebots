import { randomUUID } from "node:crypto";

export async function seed(world) {
  const home = { spaceId: world.id("home") };
  const device = (name, extra = {}) =>
    world.insert("user_devices", {
      id: world.id(`bots-${name}`),
      userId: world.id("ann"),
      name,
      platform: "macos",
      tokenHash: world.id(name),
      ...extra,
    });
  await device("computer");
  await device("unpaired", { revokedAt: new Date() });
  await device("mobile", { kind: "mobile" });
  await device("theirs", { userId: world.id("bob") });
  const computer = (name, space, extra = {}) =>
    world.insert("computers", {
      id: world.id(`bots-computer-${name}`),
      spaceId: world.id(space),
      userId: world.id("ann"),
      kind: "docker",
      scope: "dedicated",
      scopeKey: world.id(name),
      homeKey: world.id(name),
      updatedAt: new Date(),
      ...extra,
    });
  await world.space("alone", "org", ["ann"]);
  await computer("home", "home");
  await computer("alone", "alone");
  await computer("team", "alone", { scope: "team" });
  await computer("bob", "alone", { userId: world.id("bob") });
  const route = (name, hosts = []) => ({ deviceId: world.id(`bots-${name}`), hosts });
  const bot = (name, person, space, extra) => world.bot(`bots-${name}`, person, space, extra);
  await bot("plain", "ann", "home", {});
  await bot("shared", "ann", "home", {
    computerId: world.id("bots-computer-home"),
    browserEgress: { ...route("computer", ["www.example.com"]), revision: randomUUID() },
  });
  for (const name of ["unpaired", "mobile", "theirs"])
    await bot(name, "ann", "home", { browserEgress: route(name) });
  await bot("revision", "ann", "home", { browserEgress: { revision: randomUUID() } });
  await bot("odd", "ann", "home", { browserEgress: route("computer", ["not a host"]) });
  await bot("private", "ann", "home", { conversationMode: "private" });
  await bot("selected", "bob", "home", { access: "selected" });
  await bot("hidden", "ann", "home", { access: "selected" });
  await bot("member", "ann", "home", { access: "selected", conversationMode: "private" });
  await world.insert("bot_members", {
    ...home,
    botId: world.id("bots-member"),
    userId: world.id("bob"),
  });
  await bot("archived", "ann", "home", { archivedAt: new Date() });
  await bot("alone", "ann", "alone", {
    computerId: world.id("bots-computer-alone"),
    browserEgress: route("computer"),
  });
  await bot("team", "ann", "alone", { computerId: world.id("bots-computer-team") });
  await bot("of-bob", "ann", "alone", { computerId: world.id("bots-computer-bob") });
}

const step = (call, bot, as = "ann", space = undefined) => ({
  call: `bots/${call}`,
  name: `${call} ${bot} ${as}`,
  as,
  input: (world) => ({ botId: world.id(`bots-${bot}`) }),
  headers: (world) => (space ? { "x-rakazo-space-id": world.id(space) } : {}),
});
const home =
  "plain shared unpaired mobile theirs revision odd private selected hidden member archived missing";

export const steps = [
  ...home
    .split(" ")
    .flatMap((bot) => [step("browserEgress", bot), step("browserEgress", bot, "bob")]),
  ...["alone", "team", "of-bob"].map((bot) => step("browserEgress", bot, "ann", "alone")),
  step("clearBrowserEgress", "shared", "bob"),
  ...["shared", "plain", "private", "archived"].map((bot) => step("clearBrowserEgress", bot)),
  step("browserEgress", "shared"),
  { call: "bots/browserEgress", as: "ann", input: {} },
];
export const tables = ["bots", "threads"];
