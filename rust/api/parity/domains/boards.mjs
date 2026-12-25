const labs = (world, person, on) =>
  world.owner.query(`UPDATE "user" SET "labs" = $2 WHERE "id" = $1`, [world.id(person), on]);

export async function seed(world) {
  await labs(world, "ann", ["board"]);
  await labs(world, "cat", ["board"]);
  await labs(world, "bob", []);
  await world.space("plain", "org", ["ann"], { name: "  " });
  await world.bot("board-bot", "ann");
}

/** Tickets on the board the first call made. */
async function tickets(world) {
  const boardId = world.saved.board;
  const ticket = (number, title, extra = {}) =>
    world.insert("tickets", {
      id: world.id(`ticket-${number}`),
      boardId,
      spaceId: world.id("home"),
      number,
      title,
      updatedAt: new Date(Date.UTC(2026, 0, number)),
      createdAt: new Date(Date.UTC(2026, 0, number)),
      ...extra,
    });
  await ticket(1, "First 100%", { priority: " high ", description: "a\\b under_score" });
  await ticket(2, "Second", {
    status: "waiting",
    priority: "asap",
    assigneeBotId: world.id("board-bot"),
  });
  await ticket(3, "Third", { status: "done", completedAt: new Date(Date.UTC(2026, 0, 3)) });
  await ticket(4, "Fourth", { status: "closed", archivedAt: new Date(Date.UTC(2026, 0, 4)) });
  await world.insert("ticket_comments", {
    id: world.id("by-bot"),
    ticketId: world.id("ticket-1"),
    spaceId: world.id("home"),
    authorBotId: world.id("board-bot"),
    authorUserId: world.id("ann"),
    body: "Done",
    createdAt: new Date(Date.UTC(2026, 0, 5)),
    updatedAt: new Date(Date.UTC(2026, 0, 5)),
  });
}

const call = (path, name, input, extra = {}) => ({
  call: path,
  name: `${path} ${name}`,
  as: "ann",
  input,
  ...extra,
});
const find = (name, input) => call("tickets/list", name, input);
const ticket = (id, more) => (world) => ({ ticketId: world.id(id), ...more });

export const steps = [
  call("boards/get", "first opened", undefined, {
    save: (world, board) => {
      world.saved.board = board.id;
    },
  }),
  call("boards/get", "without the feature", undefined, { as: "bob" }),
  call("tickets/list", "wrong input without the feature", { q: 1 }, { as: "bob" }),
  call("boards/get", "of a Space without a name", undefined, {
    headers: (world) => ({ "x-rakazo-space-id": world.id("plain") }),
  }),
  call("boards/list", "", undefined),
  call("boards/rename", "both", { name: "Work\u202e", ticketPrefix: "abc" }),
  call("boards/rename", "the same prefix", { ticketPrefix: "ABC" }),
  call("boards/rename", "nothing", {}),
  call("boards/rename", "a wrong prefix", { ticketPrefix: "1" }),
  {
    ...call("boards/rename", "without tickets, after some", { ticketPrefix: "new" }),
    before: (world) =>
      world.owner.query(`UPDATE "boards" SET "nextNumber" = 9 WHERE "id" = $1`, [
        world.saved.board,
      ]),
  },
  { ...find("all", {}), before: tickets },
  call("boards/rename", "with tickets", { ticketPrefix: "no" }),
  call("boards/rename", "a name with tickets", { name: "Tasks", ticketPrefix: "new" }),
  find("open", { scope: "open" }),
  find("archived", { scope: "archived" }),
  find("by status", { status: "done" }),
  find("by bot", (world) => ({ assigneeBotId: world.id("board-bot") })),
  find("for a percent sign", { q: " 0% " }),
  find("for an underscore", { q: "R_S" }),
  find("for a backslash", { q: "a\\B" }),
  find("on the board", ({ saved }) => ({ boardId: saved.board })),
  find("on another board", { boardId: "other" }),
  call("tickets/get", "by id", (world) => ({ id: world.id("ticket-1") })),
  call("tickets/get", "by name", { ref: " new-2 " }),
  call("tickets/get", "by a missing name", { ref: "NEW-77" }),
  call("tickets/get", "by another prefix", { ref: "ABC-2" }),
  call("tickets/get", "by a huge number", { ref: "NEW-2147483648" }),
  call("tickets/get", "by a missing id", { id: "nope" }),
  call("tickets/get", "by nothing", {}),
  call("tickets/get", "by both", (world) => ({ id: world.id("ticket-1"), ref: "x" })),
  call("tickets/comment", "", ticket("ticket-1", { body: " Hello \u0000 " })),
  call("tickets/comment", "empty", ticket("ticket-1", { body: " " })),
  call("tickets/comment", "on a missing ticket", ticket("missing", { body: "Hello" })),
  call("tickets/comments", "", ticket("ticket-1")),
  call("tickets/comments", "of a missing ticket", ticket("missing")),
  call("tickets/get", "changed by its comment", (world) => ({ id: world.id("ticket-1") })),
];

export const tables = ["boards", "tickets", "ticket_comments"];
