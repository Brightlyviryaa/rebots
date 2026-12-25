import { DAY, NOW } from "../world.mjs";

const at = (days) => new Date(NOW + days * DAY);
const FIELDS = [
  { id: "title", name: "Title", type: "text", primary: true, required: true },
  { id: "amount", name: "Amount", type: "number" },
  { id: "paid", name: "Paid", type: "boolean", required: true },
  { id: "due", name: "Due", type: "date" },
  {
    id: "stage",
    name: "Stage",
    type: "select",
    options: [
      { id: "open", label: " Open " },
      { id: "won", label: "Éxito" },
    ],
  },
  { id: "tags", name: "Tags", type: "multi_select" },
  { id: "links", name: "Links", type: "relation" },
  { id: "people", name: "People", type: "relation", targetCollectionId: "people" },
  { id: "7", name: "Seven", type: "url" },
];

export async function seed(world) {
  for (const person of ["ann", "bob"])
    await world.owner.query(`UPDATE "user" SET "labs" = $2 WHERE "id" = $1`, [
      world.id(person),
      person === "ann" ? ["collections", "unknown"] : ["mail"],
    ]);
  await world.owner.query(`UPDATE "user" SET "labs" = '{collections}' WHERE "id" = $1`, [
    world.id("cat"),
  ]);
  const collection = (id, extra) =>
    world.insert("collections", {
      id: world.id(id),
      spaceId: world.id("home"),
      name: `List ${id}`,
      fields: JSON.stringify(
        FIELDS.map((field) => ({
          ...field,
          ...(field.targetCollectionId ? { targetCollectionId: world.id("people") } : {}),
        })),
      ),
      views: "[]",
      updatedAt: at(-1),
      ...extra,
    });
  await collection("deals", { icon: "🗂", iconColor: "plaid", updatedAt: at(-2) });
  await collection("people", { memberUserId: world.id("ann"), updatedAt: at(-3) });
  await collection("bobs", { memberUserId: world.id("bob") });
  await collection("odd", {
    fields: JSON.stringify([{ id: "x" }]),
    views: "{}",
    updatedAt: at(-4),
  });
  await collection("old", { archivedAt: at(-1), updatedAt: at(-5) });
  await collection("calendar", { kind: "calendar", updatedAt: at(-6) });
  await collection("away", { spaceId: world.id("away") });
  await world.insert("sidebar_pins", {
    id: world.id("pin"),
    spaceId: world.id("home"),
    userId: world.id("ann"),
    collectionId: world.id("odd"),
    position: 1,
  });
  // Written before content was sealed.
  const record = (id, list, values, extra) =>
    world.insert("collection_records", {
      id: world.id(id),
      spaceId: world.id("home"),
      collectionId: world.id(list),
      values: JSON.stringify(values),
      updatedAt: at(-1),
      ...extra,
    });
  await record("plain", "deals", { title: " Plain ", amount: "old", 10: 1, a: [1, "Needle"] });
  await record("other", "deals", { name: "Named" }, { updatedAt: at(-2) });
  await record("put-away", "deals", { title: "Gone" }, { archivedAt: at(-1), updatedAt: at(-3) });
  await record("broken", "odd", [1, 2]);
  await record("person", "people", { title: "", 7: "https://seven.example" });
  await record("bobs-record", "bobs", { title: "Secret" });
  for (const [index, kind] of ["mail", "run", "note"].entries())
    await world.insert("collection_record_activities", {
      id: world.id(`activity-${kind}`),
      spaceId: world.id("home"),
      recordId: world.id("plain"),
      memberUserId: kind === "run" ? world.id("bob") : null,
      kind,
      sourceId: `source-${index}`,
      occurredAt: at(-index),
      createdAt: at(-1),
    });
}

const call = (path, name, input, extra = {}) => ({
  call: `collections/${path}`,
  name: `${path} ${name}`,
  as: "ann",
  input,
  ...extra,
});
const of = (id, extra) => (world) => ({
  collectionId: world.id(id),
  ...(typeof extra === "function" ? extra(world) : extra),
});
const save = (name, values, extra = {}, more = {}) =>
  call(
    "records/save",
    name,
    (world) => ({
      collectionId: world.id("deals"),
      values,
      ...(typeof extra === "function" ? extra(world) : extra),
    }),
    more,
  );
const keep = (name) => (world, record) => {
  world.saved[name] = record?.id;
};
const good = { title: "Good", paid: true };
const search = (query, extra = {}, more = {}) =>
  call("records/list", `for ${query}`, of("deals", { query, ...extra }), more);
const key = (kind, value) => ({ kind, value });

export const steps = [
  call("list", "", {}),
  call("list", "with old ones", { includeArchived: true }),
  call("list", "without the feature", {}, { as: "bob" }),
  call("list", "wrong input without the feature", { includeArchived: 1 }, { as: "bob" }),
  call("list", "in another Space", {}, { as: "cat" }),
  call("get", "", of("deals")),
  call("get", "again, warned of once", of("odd")),
  call("get", "an old one", of("old")),
  call("get", "bob's", of("bobs")),
  call("get", "elsewhere", of("away")),
  call(
    "create",
    "",
    { name: " New \u202elist ", fields: FIELDS, kind: "crm" },
    { save: keep("crm") },
  ),
  call("create", "a second of its kind", { name: "New", fields: FIELDS, kind: "crm" }),
  call(
    "create",
    "own",
    {
      name: "Mine",
      memberOnly: true,
      icon: null,
      iconColor: "teal",
      fields: [
        {
          id: " a ",
          name: "A\u0000",
          type: "text",
          options: [{ id: "\u202ex", label: "\u202ey" }],
        },
      ],
      views: [],
    },
    { save: keep("mine") },
  ),
  call("create", "with views", {
    name: "Views",
    fields: [{ id: "a", name: "A", type: "text" }],
    views: [{ id: "v", name: "V", type: "table", visibleFieldIds: ["a"], sortDirection: "desc" }],
  }),
  call("create", "nothing", { name: " ", fields: [] }),
  call("update", "a name", of("deals", { name: "Deals", icon: null })),
  call(
    "update",
    "views and color",
    of("deals", { views: [{ id: "v", name: "V", type: "board" }], iconColor: "red" }),
  ),
  call("update", "nothing", of("people")),
  call("update", "an old one", of("old", { name: "No" })),
  call("update", "bob's", of("bobs", { name: "No" })),

  save(
    "a record",
    {
      ...good,
      amount: " 0x1F ",
      due: "2026-02-28",
      stage: "éxito",
      tags: ["b", 2, "b", ""],
      7: true,
      startsAt: "ignored",
      title: "Good \u202e\u0000 title",
    },
    {},
    { save: keep("first") },
  ),
  save(
    "defaults",
    { title: 5 },
    { startsAt: "2026-01-01T10:00:00.1239+07:00", endsAt: null, allDay: true },
    { save: keep("second") },
  ),
  save("without what is required", { paid: true }),
  save("an empty title", { title: "  " }),
  save("an unknown field", { ...good, ["nope".repeat(40)]: 1 }),
  save("a bad number", { ...good, amount: "12a" }),
  save("an endless number", { ...good, amount: "1e999" }),
  save("a number as a list", { ...good, amount: [] }),
  save("a bad switch", { title: "a", paid: "yes" }),
  save("a switch as text", { title: "a", paid: "false" }, {}, { save: keep("third") }),
  save("a bad date", { ...good, due: "2026-02-30" }),
  save("a moment as a date", { ...good, due: " 2026-02-28T10:00:00.5+07 " }),
  save("a bad choice", { ...good, stage: "lost" }),
  save("a choice as an object", { ...good, stage: { id: "open" } }),
  save("too many choices", { ...good, tags: Array.from({ length: 101 }, (_, index) => index) }),
  save("long text", { ...good, title: "é".repeat(20_001) }),
  save("ends before it starts", good, {
    startsAt: "2026-01-02T00:00Z",
    endsAt: "2026-01-01T00:00Z",
  }),
  save("in another's list", good, (world) => ({ collectionId: world.id("bobs") })),
  save("in an old list", good, (world) => ({ collectionId: world.id("old") })),
  save("in an odd list", {}, (world) => ({ collectionId: world.id("odd") })),
  save("in an odd list, a value", good, (world) => ({ collectionId: world.id("odd") })),

  save("a change", { amount: null, stage: "open" }, ({ saved }) => ({
    recordId: saved.first,
    startsAt: "2026-03-01T00:00:00Z",
  })),
  save("a change that ends too early", {}, ({ saved }) => ({
    recordId: saved.first,
    endsAt: "2026-02-01T00:00:00Z",
  })),
  save("clearing what is required", { title: null }, ({ saved }) => ({ recordId: saved.first })),
  save("a change to a plain record", { stage: "open" }, (world) => ({
    recordId: world.id("plain"),
  })),
  save("a missing record", {}, (world) => ({ recordId: world.id("missing") })),
  save("a record of another list", {}, (world) => ({ recordId: world.id("person") })),
  save("bringing one back", {}, (world) => ({ recordId: world.id("put-away"), unarchive: true })),

  save(
    "keys",
    good,
    {
      keys: [
        key("email", " Ann@Example.com "),
        key("domain", "HTTPS://www.Example.com/path"),
        key("handle", "@@Ann"),
        key("phone", "+1 (555) 010-0.0"),
        key("source", " Crm:1 "),
        key("email", "ann@example.com"),
      ],
    },
    { save: keep("keyed") },
  ),
  save(
    "found by a key",
    { amount: 3 },
    { keys: [key("email", "ANN@example.com"), key("email", "new@example.com")] },
  ),
  save("its keys replaced", {}, ({ saved }) => ({
    recordId: saved.keyed,
    keys: [key("handle", "ann")],
  })),
  save("a taken key", {}, ({ saved }) => ({ recordId: saved.first, keys: [key("handle", "Ann")] })),
  save("an empty key", good, { keys: [key("handle", "@@")] }),
  save("no keys", {}, ({ saved }) => ({ recordId: saved.keyed, keys: [] })),
  save("a new key", { title: "By key", paid: 1 }, { keys: [key("source", "x")] }),
  save("a new key again", { title: "By key", paid: true }, { keys: [key("source", "x")] }),

  save(
    "links",
    good,
    (world) => ({
      relations: {
        links: [world.id("other"), world.id("plain"), world.id("other")],
        people: [world.id("person")],
      },
    }),
    { save: keep("linked") },
  ),
  save("links as values", {}, ({ saved }) => ({
    recordId: saved.linked,
    values: { links: saved.linked },
  })),
  save("a link to the wrong list", good, (world) => ({
    relations: { people: [world.id("plain")] },
  })),
  save("a link to another's record", good, (world) => ({
    relations: { links: [world.id("bobs-record")] },
  })),
  save("a link from no such field", good, { relations: { title: [] } }),
  save("links again", {}, (world) => ({
    recordId: world.saved.linked,
    // Both fields, so each side stores the links in one order.
    relations: { links: [world.id("other"), world.id("plain")], people: [world.id("person")] },
  })),
  call("records/relations", "from", (world) => ({
    collectionId: world.id("deals"),
    recordId: world.saved.linked,
  })),
  call(
    "records/relations",
    "to",
    of("deals", (world) => ({ recordId: world.id("plain") })),
  ),
  call("records/relations", "of a missing record", of("deals", { recordId: "nope" })),
  call(
    "records/activities",
    "",
    of("deals", (world) => ({ recordId: world.id("plain") })),
  ),
  call(
    "records/activities",
    "of a record elsewhere",
    of("deals", (world) => ({ recordId: world.id("person") })),
  ),

  call(
    "records/archive",
    "",
    of("deals", ({ saved }) => ({ recordId: saved.second })),
  ),
  call(
    "records/archive",
    "back",
    of("deals", ({ saved }) => ({ recordId: saved.second, archived: false })),
  ),
  call(
    "records/archive",
    "again",
    of("deals", ({ saved }) => ({ recordId: saved.third })),
  ),
  call("records/archive", "a missing record", of("deals", { recordId: "nope" })),

  call("records/list", "", of("deals")),
  call("records/list", "with old ones", of("deals", { includeArchived: true, limit: 4 })),
  call("records/list", "of an odd list", of("odd")),
  call("records/list", "of an old list", of("old")),
  call("records/list", "read across", of("deals", { includeArchived: true }), { crossed: true }),
  search("needle"),
  search("goo"),
  search("GOOD", { limit: 1 }),
  search("GOOD title"),
  search("%"),
  search("  "),
  search("ood"),
  search("gone", { includeArchived: true }),
  search("ex", {}, { name: "part of a key" }),
  search("ex", {}, { name: "search across", crossed: true }),
  {
    ...search("many", { limit: 500 }),
    name: "search many",
    before: async (world) => {
      for (let index = 0; index < 450; index++)
        await world.insert("collection_records", {
          id: world.id(`many-${String(index).padStart(3, "0")}`),
          spaceId: world.id("home"),
          collectionId: world.id("people"),
          values: { title: index % 2 ? "Many" : "Few" },
          updatedAt: at(-(index % 7)),
        });
    },
    input: (world) => ({ collectionId: world.id("people"), query: "many", limit: 220 }),
  },

  call("archive", "", of("odd")),
  call("archive", "back", of("odd", { archived: false })),
  call("archive", "the calendar", of("calendar")),
  call("archive", "the calendar, back", of("calendar", { archived: false })),
  call("archive", "bob's", of("bobs")),
  call("list", "at the end", {}),
];

export const tables = [
  "collections",
  "collection_records",
  "collection_record_keys",
  "collection_record_relations",
  "sidebar_pins",
];
