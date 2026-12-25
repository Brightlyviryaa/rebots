import { randomUUID } from "node:crypto";

const DAY = 86_400_000;
const day = (count, hours = 0) => new Date(Date.UTC(2027, 2, 1 + count, hours));
const iso = (count, hours) => day(count, hours).toISOString();

export async function seed(world) {
  const labs = `UPDATE "user" SET "labs" = '{calendar,collections}' WHERE "id" = ANY($1)`;
  await world.owner.query(labs, [[world.id("ann"), world.id("bob")]]);
  const bot = (name, person, extra) => world.bot(`calendar-${name}`, person, "home", extra);
  await bot("shared", "gone", {});
  await bot("private", "gone", { access: "selected" });
  await bot("member", "gone", { access: "selected", conversationMode: "private" });
  await bot("own", "ann", { access: "selected", conversationMode: "private" });
  await world.insert("bot_members", {
    spaceId: world.id("home"),
    botId: world.id("calendar-member"),
    userId: world.id("bob"),
    createdAt: day(0),
  });
  const routine = (name, crons, extra = {}, of = "shared") =>
    world.insert("routines", {
      id: world.id(`routine-${name}`),
      spaceId: world.id("home"),
      botId: world.id(`calendar-${of}`),
      userId: world.id("gone"),
      name,
      prompt: "Hello",
      crons,
      active: true,
      timezone: "America/New_York",
      createdAt: day(-100),
      updatedAt: day(0),
      ...extra,
    });
  await routine("daily", ["30 2 * * *"]);
  await routine("Daily", ["30 2 * * *"]);
  await routine("éclair", ["30 2 1-20 * *"], { endsAt: day(20) });
  await routine("weekly", ["0 9 * * mon", " 0 9 * * thu "], { timezone: "Mars/Base" });
  await routine("twice", ["0 9 * * *", "0 10 * * *"]);
  await routine("busy", ["*/5 * * * *"]);
  await routine("broken", ["0 9 * * 8"]);
  await routine("once", ["@once"], { nextRunAt: day(5, 3) });
  await routine("every third", ["0 0 */3 * *"], { nextRunAt: day(4, 5) });
  await routine("off", ["0 8 * * *"], { active: false });
  await routine("none", []);
  await routine("new", ["0 7 * * *"], { createdAt: day(25) });
  await routine("restricted", ["0 6 * * *"], {}, "private");
  await routine("for bob", ["0 5 * * *"], { memberUserId: world.id("bob") }, "member");
  await routine("of bob", ["0 4 * * *"], { userId: world.id("bob") }, "member");
  await routine("of gone", ["0 3 * * *"], {}, "member");
  await routine("by ann", ["0 2 * * *"], { userId: world.id("ann") }, "own");
  const meeting = (name, status, extra = {}) =>
    world.insert("meeting_sessions", {
      id: world.id(`meeting-${name}`),
      spaceId: world.id("home"),
      botId: world.id("calendar-shared"),
      userId: world.id("ann"),
      provider: "none",
      platform: "zoom",
      status,
      expiresAt: day(60),
      scheduledFor: day(6, 1),
      ...extra,
    });
  await meeting("planned", "joining");
  await meeting("over", "ready", { closedAt: day(6, 2), scheduledFor: day(6) });
  await meeting("failed", "failed", { scheduledFor: day(7) });
  await meeting("reserved", "reserved");
  await meeting("other", "ended", { userId: world.id("bob") });
  await world.insert("meeting_calendar_connections", {
    id: world.id("meetings"),
    spaceId: world.id("home"),
    userId: world.id("ann"),
    provider: "google",
  });
  const booking = (event, session, at) =>
    world.insert("meeting_calendar_bookings", {
      connectionId: world.id("meetings"),
      eventId: event,
      sessionId: world.id(`meeting-${session}`),
      startsAt: at,
      configDigest: "digest",
    });
  await booking("known", "planned", day(6, 1));
  await booking("waiting", "reserved", day(8, 1));
  await booking("late", "nobody", day(80));
}

const call = (path, name, input, extra = {}) => ({
  call: `calendar/${path}`,
  name: `${path} ${name}`,
  as: "ann",
  input,
  ...extra,
});
const range = (name, from, to, extra) =>
  call("range", name, { from: iso(from), to: iso(to), ...extra?.input }, extra?.step);
const saved = (name) => ({
  save: (world, entry) => {
    world.saved[name] = entry.recordId;
  },
});
const entry = (name, more) => (world) => ({ recordId: world.saved[name], ...more });

/** Two lists beside the calendar: one of another member, and one that holds anything. */
async function lists(world) {
  const list = (name, extra) =>
    world.insert("collections", {
      id: world.id(`calendar-${name}`),
      spaceId: world.id("home"),
      name,
      fields: JSON.stringify([{ id: "what", name: "What", type: "text", primary: true }]),
      views: "[]",
      updatedAt: day(0),
      ...extra,
    });
  await list("open");
  await list("cats", { memberUserId: world.id("bob") });
  await list("odd", { fields: JSON.stringify("odd") });
  await list("put away", { archivedAt: day(0) });
  const record = (list, values, at, extra = {}) =>
    world.insert("collection_records", {
      id: world.id(extra.id ?? randomUUID()),
      spaceId: world.id("home"),
      collectionId: world.id(`calendar-${list}`),
      values: JSON.stringify(values),
      startsAt: at,
      updatedAt: day(0),
      ...Object.fromEntries(Object.entries(extra).filter(([key]) => key !== "id")),
    });
  await record("open", { what: "Open", status: "waiting", notes: " " }, day(3), { id: "open-1" });
  await record("open", { what: "All day" }, day(3), { id: "open-2", allDay: true });
  await record("open", { what: "Long" }, day(-5), { id: "open-3", endsAt: day(1) });
  await record("open", { what: "Ended" }, day(-5), { id: "open-4", endsAt: day(0) });
  await record("open", { what: "No time" }, null, { id: "open-5" });
  await record("cats", { what: "Cat's" }, day(3), { id: "cats" });
  await record("odd", { title: "Odd list" }, day(3), { id: "odd" });
  await record("put away", { what: "Away" }, day(3), { id: "away" });
  await record("open", "odd", day(9), { id: "open-6" });
}
const many = (count, status) => async (world) => {
  await world.owner.query(
    `INSERT INTO "collection_records" ("id", "spaceId", "collectionId", "values", "startsAt", "updatedAt")
     SELECT $1 || lpad(n::text, 5, '0'), $2, $3, jsonb_build_object('what', n::text, 'status', $4::text),
       $5::timestamp + (n / 3) * interval '1 minute', now() FROM generate_series(1, $6::int) AS n`,
    [
      world.id(`many-${status}-`),
      world.id("home"),
      world.id("calendar-open"),
      status,
      day(100),
      count,
    ],
  );
};

export const steps = [
  call("range", "without the feature", {}, { as: "cat" }),
  range("before there is a calendar", 0, 40),
  call(
    "createEntry",
    "first",
    {
      title: " Lunch ",
      startsAt: iso(2, 12),
      endsAt: iso(2, 13),
      notes: "With \u0000 Bob",
    },
    saved("lunch"),
  ),
  call(
    "createEntry",
    "short",
    { title: "Short", startsAt: "2027-03-04T10:00:00+02:00", notes: "" },
    saved("short"),
  ),
  call(
    "createEntry",
    "all day",
    {
      title: "Holiday",
      startsAt: iso(3),
      allDay: true,
      status: "cancelled",
      notes: null,
    },
    saved("holiday"),
  ),
  call("createEntry", "that ends before it starts", {
    title: "Back",
    startsAt: iso(3),
    endsAt: iso(2),
  }),
  call("createEntry", "without a time", { title: "Never", startsAt: "soon" }),
  call(
    "updateEntry",
    "",
    entry("lunch", { title: "Late lunch", status: "done", startsAt: iso(2, 12.5) }),
    { crossed: true },
  ),
  call(
    "updateEntry",
    "everything",
    entry("short", {
      title: "Longer",
      startsAt: iso(4, 8),
      endsAt: iso(4, 9),
      allDay: true,
      notes: "Note",
      status: "planned",
    }),
  ),
  call("updateEntry", "cleared", entry("short", { endsAt: null, notes: null, allDay: false })),
  call("updateEntry", "to end before it starts", entry("lunch", { endsAt: iso(1) })),
  call("updateEntry", "to start after it ends", entry("lunch", { startsAt: iso(9) })),
  call("updateEntry", "that is missing", { recordId: "missing", title: "x" }),
  { ...range("with lists", 0, 40), before: lists },
  range("with what was called off", 0, 40, { input: { includeCancelled: true } }),
  range("for another member", 0, 40, { step: { as: "bob" } }),
  range("across a clock change", 10, 20),
  range("half a year", 0, 186),
  range("too long", 0, 187),
  range("backwards", 1, 0),
  range("read across", 0, 10, { step: { crossed: true } }),
  call("updateEntry", "of another list", (world) => ({ recordId: world.id("open-1"), title: "x" })),
  call("updateEntry", "of another member", (world) => ({ recordId: world.id("cats"), title: "x" })),
  call("deleteEntry", "of another list", (world) => ({ recordId: world.id("open-1") })),
  call("deleteEntry", "", entry("holiday", {})),
  call("deleteEntry", "again", entry("holiday", {})),
  { ...range("many", 90, 120), before: many(1200, "planned") },
  {
    ...range("many called off", 90, 120),
    before: async (world) => {
      const calledOff = `UPDATE "collection_records" SET "values" = '{"status": "cancelled"}' WHERE "id" LIKE $1 AND "id" < $2`;
      await world.owner.query(calledOff, [world.id("many-%"), world.id("many-planned-00900")]);
    },
  },
  {
    ...call("createEntry", "on a calendar put away", { title: "Back again", startsAt: iso(10) }),
    before: (world) =>
      world.owner.query(
        `UPDATE "collections" SET "archivedAt" = now() WHERE "kind" = 'calendar' AND "spaceId" = $1`,
        [world.id("home")],
      ),
  },
  range("at the end", 0, (5 * DAY) / DAY),
];

export const tables = ["collections", "collection_records"];
