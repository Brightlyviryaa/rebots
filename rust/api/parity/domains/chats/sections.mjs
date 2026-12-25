import { ago } from "../../world.mjs";

export async function seed(world) {
  const section = (name, extra = {}) =>
    world.insert("bot_sections", {
      id: world.id(`section-${name}`),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      name,
      position: 3,
      createdAt: ago(2),
      updatedAt: ago(2),
      ...extra,
    });
  await section("Work");
  await section("Home", { position: 1, userId: world.id("bob") });
  await section("Later", { createdAt: ago(1) });
  await section("Elsewhere", { spaceId: world.id("away") });
  await world.space("going", "org", ["ann"], { deletingAt: new Date() });
  const bot = (name, person, extra) => world.bot(`sections-${name}`, person, "home", extra);
  await bot("ann", "ann", { sectionId: world.id("section-Work") });
  await bot("bob", "bob", {});
  await bot("editable", "ann", { spaceRole: "editor" });
  await bot("used", "ann", { spaceRole: "user" });
  await bot("private", "ann", { conversationMode: "private", spaceRole: "editor" });
  await bot("hidden", "ann", { access: "selected" });
  await bot("gone", "ann", { archivedAt: new Date(), sectionId: world.id("section-Work") });
  const group = (name, extra) =>
    world.insert("chat_groups", {
      id: world.id(`sections-${name}`),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      name,
      updatedAt: ago(1),
      ...extra,
    });
  await group("group", { sectionId: world.id("section-Work") });
  await group("old", { archivedAt: new Date() });
}

const call = (path, as, input, name) => ({
  call: `botSections/${path}`,
  as,
  name: `botSections/${path} ${as} ${name ?? JSON.stringify(input)}`,
  input,
});
const filing = (as, kind, chat, name) =>
  call(
    "create",
    as,
    (world) => ({ [kind]: world.id(`sections-${chat}`), name }),
    `${chat} ${name}`,
  );
const naming = (as, section, name) =>
  call("update", as, (world) => ({ sectionId: world.id(section), name }), `${section} ${name}`);
const removing = (as, section) =>
  call("remove", as, (world) => ({ sectionId: world.id(section) }), section);

export const steps = [
  call("list", "ann"),
  call("list", "cat"),
  call("create", "ann", { name: "New" }),
  call("create", "bob", { name: "New" }),
  call("create", "bob", { name: "" }),
  call("create", "bob", { name: " Tidy \u202e" }),
  {
    ...call("create", "ann", { name: "Too late" }),
    headers: (world) => ({ "x-rakazo-space-id": world.id("going") }),
  },
  call("create", "ann", { name: "Fresh", botId: "", groupId: "" }),
  filing("ann", "botId", "ann", "Home"),
  filing("ann", "botId", "bob", "Made for it"),
  filing("bob", "botId", "bob", "Work"),
  filing("bob", "botId", "editable", "Work"),
  filing("bob", "botId", "used", "Work"),
  filing("bob", "botId", "private", "Work"),
  filing("bob", "botId", "hidden", "Work"),
  filing("ann", "botId", "hidden", "Work"),
  filing("ann", "botId", "gone", "Home"),
  filing("bob", "groupId", "group", "Later"),
  filing("bob", "groupId", "old", "Later"),
  filing("cat", "groupId", "group", "Later"),
  naming("bob", "section-Work", "Work"),
  naming("bob", "section-Work", "Home"),
  naming("bob", "section-Work", "Office"),
  naming("bob", "section-Work", "Work\u202e"),
  naming("ann", "section-Elsewhere", "Mine"),
  naming("ann", "section-none", "Mine"),
  removing("bob", "section-Elsewhere"),
  removing("bob", "section-Work"),
  removing("bob", "section-Work"),
  removing("ann", "section-Later"),
  call("list", "ann"),
];

export const tables = ["bot_sections", "bots", "chat_groups"];
