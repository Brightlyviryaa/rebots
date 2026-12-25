import { ago } from "../world.mjs";

/** One bot for each way to share it, with who can use and change it. */
export async function sharedBots(world, prefix) {
  const bot = (name, extra, person = "ann") =>
    world.bot(`${prefix}-${name}`, person, "home", { name, ...extra });
  await bot("open", {});
  await bot("use", { spaceRole: "user" });
  await bot("private", { conversationMode: "private" });
  await bot("selected", { access: "selected" });
  await bot("secret", { access: "selected", conversationMode: "private" });
  await bot("bobs", { access: "selected", spaceRole: "user" }, "bob");
  await bot("archived", { archivedAt: ago(1) });
  await world.bot(`${prefix}-away`, "cat", "away");
  const member = (name, role) =>
    world.insert("bot_members", {
      spaceId: world.id("home"),
      botId: world.id(`${prefix}-${name}`),
      userId: world.id("bob"),
      role,
    });
  await member("selected", "editor");
  await member("secret", "user");
}

export const BOTS = "open use private selected secret bobs archived away missing".split(" ");

export async function seed(world) {
  await sharedBots(world, "notes");
  let number = 0;
  const item = (name, bot, extra = {}) =>
    world.insert("scratchpad_items", {
      id: world.id(`note-${name}`),
      spaceId: world.id("home"),
      botId: world.id(`notes-${bot}`),
      userId: world.id("ann"),
      title: name,
      createdAt: ago(5 + number),
      updatedAt: ago(5 + number++),
      ...extra,
    });
  await item("first", "open", { notes: "Some" });
  await item("parked", "open", { status: "parked" });
  await item("done", "open", { status: "done", userCompletedAt: ago(1) });
  await item("odd", "open", { status: "waiting" });
  for (const bot of ["use", "private", "selected", "secret", "bobs", "archived"])
    await item(bot, bot);
  const own = (name, bot, person) =>
    item(name, bot, { userId: world.id(person), memberUserId: world.id(person) });
  await own("own-ann", "private", "ann");
  await own("own-bob", "private", "bob");
  await item("away", "away", { spaceId: world.id("away"), userId: world.id("cat") });
}

const list = (bot, as, input = {}) => ({
  call: "scratchpad/list",
  name: `list ${bot} ${as} ${JSON.stringify(input)}`,
  as,
  input: (world) => ({ ...input, botId: world.id(`notes-${bot}`) }),
});
const create = (bot, as, input) => ({
  call: "scratchpad/create",
  name: `create ${bot} ${as} ${JSON.stringify(input).slice(0, 60)}`,
  as,
  input: (world) => ({ ...input, botId: world.id(`notes-${bot}`) }),
  save: (world, item) => {
    if (item?.id) world.known.set(item.id, "made");
  },
});
const change = (item, as, input) => ({
  call: "scratchpad/update",
  name: `update ${item} ${as} ${JSON.stringify(input)}`,
  as,
  input: (world) => ({ ...input, itemId: world.id(`note-${item}`) }),
});
const remove = (item, as) => ({
  call: "scratchpad/remove",
  name: `remove ${item} ${as}`,
  as,
  input: (world) => ({ itemId: world.id(`note-${item}`) }),
});

const PEOPLE = ["ann", "bob"];
export const steps = [
  ...BOTS.flatMap((bot) => PEOPLE.map((as) => list(bot, as))),
  list("open", "ann", { includeDone: true }),
  list("open", "ann", { includeDone: false }),
  ...["open", "parked", "done"].map((status) => list("open", "ann", { status, includeDone: true })),
  list("open", "ann", { status: "waiting" }),
  ...BOTS.flatMap((bot) => PEOPLE.map((as) => create(bot, as, { title: `From ${as}` }))),
  create("open", "ann", {
    title: "  A \u202egnp.exe\0 ",
    notes: " \ufeffx\u202e\0 ",
    status: "done",
  }),
  create("open", "ann", { title: "  " }),
  create("open", "ann", { title: "x", notes: "x".repeat(4_001) }),
  create("open", "ann", { title: "x", conversationMode: "private" }),
  create("private", "bob", { title: "x", conversationMode: "shared" }),
  create("private", "bob", { title: "x", conversationMode: "private" }),
  ...[
    "first",
    "use",
    "private",
    "selected",
    "secret",
    "bobs",
    "archived",
    "away",
    "missing",
  ].flatMap((item) => PEOPLE.map((as) => change(item, as, { notes: ` By ${as} ` }))),
  ...["own-ann", "own-bob"].flatMap((item) => PEOPLE.map((as) => change(item, as, { title: as }))),
  change("first", "ann", {}),
  change("first", "ann", { status: "open" }),
  change("first", "ann", { status: "done", title: " Done " }),
  change("first", "ann", { status: "done" }),
  change("first", "ann", { status: "parked" }),
  change("odd", "ann", { title: "Odd still" }),
  change("odd", "ann", { status: "later" }),
  ...["first", "use", "private", "own-ann", "own-bob", "missing"].flatMap((item) =>
    ["bob", "ann"].map((as) => remove(item, as)),
  ),
  list("open", "ann", { includeDone: true }),
];
export const tables = ["scratchpad_items", "threads"];
