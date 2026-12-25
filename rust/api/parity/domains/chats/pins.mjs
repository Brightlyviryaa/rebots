const missing = (world) => world.id("missing");

export async function seed(world) {
  const page = (id, extra) =>
    world.insert("pages", {
      id: world.id(id),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      title: `Page ${id}`,
      ...extra,
    });
  await page("page-1", { icon: "📄", iconColor: "blue" });
  await page("page-2", { iconColor: "plaid", visibility: "people", spaceAccess: "view" });
  await page("page-3", { visibility: "people" });
  await page("page-bob", { userId: world.id("bob") });
  await page("page-away", { spaceId: world.id("away") });
  for (const [index, person] of ["bob", "gone", "cat"].entries())
    await world.insert("page_grants", {
      id: world.id(`grant-${person}`),
      pageId: world.id("page-3"),
      userId: person === "cat" ? null : world.id(person),
      recipientEmail: `${world.id(person)}@example.com`,
      firstVersion: index + 1,
    });
  const collection = (id, extra) =>
    world.insert("collections", {
      id: world.id(id),
      spaceId: world.id("home"),
      name: `Collection ${id}`,
      fields: {},
      views: {},
      updatedAt: new Date(),
      ...extra,
    });
  await collection("collection-1", { icon: "🗂", iconColor: "teal", kind: "crm" });
  await collection("collection-bob", { memberUserId: world.id("bob") });
  await collection("collection-old", { archivedAt: new Date() });
  await world.insert("sidebar_pins", {
    id: world.id("pin-old"),
    spaceId: world.id("home"),
    userId: world.id("ann"),
    collectionId: world.id("collection-old"),
    position: 0.5,
  });
}

const page = (id) => (world) => ({ pageId: world.id(id) });
const collection = (id) => (world) => ({ collectionId: world.id(id) });
const pin = { call: "pins/pin", as: "ann" };
const unpin = { call: "pins/unpin", as: "ann" };
const all = { call: "pins/list", as: "ann", input: { includeCollections: true } };
const keep = (name) => (world, pin) => {
  world.saved[name] = pin.id;
};

export const steps = [
  { ...pin, name: "page 1", input: page("page-1"), save: keep("one") },
  { ...pin, name: "page 1 again", input: page("page-1") },
  { ...pin, name: "page 2", input: page("page-2"), save: keep("two") },
  { ...pin, name: "page 3", input: page("page-3"), save: keep("three") },
  { ...pin, name: "another's page", input: page("page-bob") },
  { ...pin, name: "a page in another Space", input: page("page-away") },
  { ...pin, name: "a missing page", input: page("missing") },
  { ...pin, name: "collection", input: collection("collection-1"), save: keep("four") },
  { ...pin, name: "another's collection", input: collection("collection-bob") },
  { ...pin, name: "an archived collection", input: collection("collection-old") },
  { ...pin, name: "nothing", input: {} },
  { ...pin, name: "both", input: { pageId: "a", collectionId: "b" } },
  { ...pin, name: "a NUL", input: { pageId: "a\u0000b" } },
  { ...all },
  { ...all, name: "pages only", input: {} },
  { ...all, name: "bob's", as: "bob" },
  {
    call: "pins/reorder",
    name: "incomplete order",
    as: "ann",
    input: ({ saved }) => ({ pinIds: [saved.four, saved.one] }),
  },
  {
    call: "pins/reorder",
    as: "ann",
    input: ({ saved }) => ({ pinIds: [saved.four, saved.three, saved.one, saved.two] }),
  },
  {
    call: "pins/reorder",
    name: "a pin twice",
    as: "ann",
    input: ({ saved }) => ({ pinIds: [saved.one, saved.one] }),
  },
  {
    call: "pins/reorder",
    name: "a missing pin",
    as: "ann",
    input: (world) => ({ pinIds: [world.saved.one, missing(world)] }),
  },
  {
    call: "pins/reorder",
    name: "another's pin",
    as: "bob",
    input: ({ saved }) => ({ pinIds: [saved.one] }),
  },
  { call: "pins/reorder", name: "no pins", as: "ann", input: { pinIds: [] } },
  { ...all, name: "in the new order" },
  { ...unpin, name: "page 3", input: page("page-3") },
  { ...unpin, name: "page 3 again", input: page("page-3") },
  { ...unpin, name: "collection", input: collection("collection-1") },
  { ...unpin, name: "nothing", input: {} },
  {
    ...pin,
    name: "one too many",
    input: page("page-3"),
    before: async (world) => {
      const owned = { spaceId: world.id("home"), userId: world.id("ann") };
      for (let index = 0; index < 197; index++) {
        const id = world.id(`many-${String(index).padStart(3, "0")}`);
        await world.insert("pages", { id, title: `Page ${index}`, ...owned });
        await world.insert("sidebar_pins", { id, pageId: id, position: index, ...owned });
      }
    },
  },
  { ...all, name: "many" },
];

export const tables = ["sidebar_pins", "audit_events", "security_events"];
