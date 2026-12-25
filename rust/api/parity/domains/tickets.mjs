// Making and changing tickets, and the runs that start for the bots that get them.
import { ago } from "../world.mjs";

export async function seed(world) {
  await world.person("holder", { labs: ["board"] });
  await world.person("mate", { labs: ["board"] });
  await world.person("without", { labs: [] });
  await world.organization("crew", { holder: "owner", mate: "member", without: "member" });
  await world.space("desk", "crew", ["holder", "mate", "without"], { isDefault: true });
  await world.space("annex", "crew", ["holder"], { name: "Annex" });
  for (const person of ["holder", "mate", "without"]) await world.session(person, person, "crew");
  const bot = async (name, person, extra = {}, space = "desk") => {
    await world.bot(name, person, space, extra);
    if (extra.thread === false) return;
    await world.thread(`chat-${name}`, name, {
      spaceId: world.id(space),
      userId: world.id(person),
    });
  };
  await bot("worker", "holder");
  await bot("second", "holder", { conversationMode: "private" });
  await world.bot("idle", "holder", "desk");
  await bot("gone-bot", "holder", { archivedAt: ago(1) });
  await bot("mates", "mate");
  await bot("away-bot", "holder", {}, "annex");
  await board(world, "desk", { ticketPrefix: "JOB" });
  await board(world, "annex");
}

const board = (world, space, extra = {}) =>
  world.insert("boards", {
    id: world.id(`board-${space}`),
    spaceId: world.id(space),
    name: "Board",
    nextNumber: 100,
    createdAt: ago(9),
    updatedAt: ago(9),
    ...extra,
  });

/** Tickets that were there before, so that the runs of new ones are easy to tell. */
async function held(world) {
  let number = 0;
  const ticket = async (name, bot, extra = {}, space = "desk") => {
    number += 1;
    await world.insert("tickets", {
      id: world.id(`t-${name}`),
      boardId: world.id(`board-${space}`),
      spaceId: world.id(space),
      number,
      title: `Ticket ${name}`,
      assigneeBotId: bot && world.id(bot),
      createdAt: ago(5),
      updatedAt: ago(4),
      ...extra,
    });
  };
  await ticket("open", "worker", { description: "Words" });
  await ticket("done", "worker", { status: "done", completedAt: ago(3) });
  await ticket("done-away", "worker", {
    status: "done",
    completedAt: ago(3),
    archivedAt: ago(2),
  });
  await ticket("archived", "worker", { archivedAt: ago(2) });
  await ticket("archived-too", "worker", { archivedAt: ago(2) });
  await ticket("mates-away", "mates", { archivedAt: ago(2) });
  await ticket("gone-away", "gone-bot", { archivedAt: ago(2) });
  await ticket("nobody", null, { archivedAt: ago(2), priority: null });
  await ticket("odd", "worker", { status: "waiting", priority: " asap " });
  await ticket("idle", "worker");
  await ticket("annex", "away-bot", {}, "annex");
}

const call = (path, input, extra = {}) => ({
  call: `tickets/${path}`,
  name: `tickets/${path} ${extra.as ?? ""} ${JSON.stringify(input).slice(0, 200)}`,
  as: "holder",
  input: (world) => {
    const given = { ...input };
    for (const name of ["assigneeBotId", "boardId"])
      if (given[name]) given[name] = world.id(given[name]);
    if (given.id) given.id = world.id(`t-${given.id}`);
    return given;
  },
  ...extra,
});
const make = (input, extra) => call("create", { title: "New", ...input }, extra);
const change = (id, input, extra) => call("update", { id, ...input }, extra);

export const steps = [
  { ...make({ assigneeBotId: "worker", title: " First\u202e\u0000 " }), before: held },
  make({
    assigneeBotId: "worker",
    boardId: "board-desk",
    description: " a\u0000b ",
    priority: "low",
  }),
  make({ assigneeBotId: "second", boardId: "board-annex" }),
  make({ assigneeBotId: "worker", boardId: "missing" }),
  make({ assigneeBotId: "missing" }),
  make({ assigneeBotId: "idle" }),
  make({ assigneeBotId: "gone-bot" }),
  make({ assigneeBotId: "mates" }),
  make({ assigneeBotId: "away-bot" }),
  make({ assigneeBotId: "mates" }, { as: "mate" }),
  make({ assigneeBotId: "worker" }, { as: "without" }),
  make({}),
  make({ assigneeBotId: "worker", title: " " }),
  make({ assigneeBotId: "worker", title: "t".repeat(201) }),
  make({ assigneeBotId: "worker", description: "d".repeat(20_001) }),
  make({ assigneeBotId: "worker", priority: "asap" }),

  change("open", {}),
  change("open", { title: " Named\u202e " }),
  change("open", { description: null, priority: null }),
  change("open", { description: "", priority: "urgent" }),
  change("open", { assigneeBotId: "worker" }),
  change("open", { assigneeBotId: "second" }),
  change("open", { assigneeBotId: "mates" }),
  change("open", { assigneeBotId: "gone-bot" }),
  change("open", { assigneeBotId: "missing" }),
  change("open", { assigneeBotId: "idle" }),
  change("open", { assigneeBotId: "worker", status: "done" }),
  change("open", { status: "closed" }),
  change("open", { assigneeBotId: "second", archived: false }),
  change("open", { status: "todo", archived: true }),
  change("open", { archived: true, status: "blocked" }),
  change("open", { archived: false }),
  change("open", { archived: false }),
  change("open", { archived: true, assigneeBotId: "worker" }),
  change("done", { status: "closed", title: "x" }),
  change("done", { status: "done", assigneeBotId: "second" }),
  change("done-away", { archived: false }),
  change("archived", { title: "Still away" }),
  change("archived", { archived: true }),
  change("archived", { archived: false }),
  change("archived-too", { archived: false, status: "done" }),
  change("mates-away", { archived: false }),
  change("gone-away", { archived: false }),
  change("nobody", { archived: false }),
  change("odd", { assigneeBotId: "second" }),
  change("odd", { assigneeBotId: "worker", status: "review" }),
  change("missing", { title: "x" }),
  change("annex", { title: "x" }),
  change("open", { title: "x" }, { as: "mate" }),
  change("open", { title: "x" }, { as: "without" }),
  change("open", { title: "" }),
  change("open", { status: "waiting" }),

  call("move", { id: "idle", status: "doing" }),
  call("move", { id: "idle", status: "done" }),
  call("move", { id: "idle", status: "todo" }),
  call("move", { id: "missing", status: "todo" }),
  call("move", { id: "idle", status: "elsewhere" }),
  call("move", { id: "idle" }),
  call("move", { id: "idle", status: "closed" }, { as: "mate" }),
];

export const tables = ["boards", "tickets", "tasks", "runs"];
export const requests = (world) => world.open("task", "prompt");
