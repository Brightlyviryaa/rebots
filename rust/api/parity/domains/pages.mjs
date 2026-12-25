import { ago, DAY, NOW } from "../world.mjs";

const sources = (declared, rest = "export default () => null;") =>
  `/* page-sources\n${typeof declared === "string" ? declared : JSON.stringify(declared)}\n*/\n${rest}`;
const widget = (fields, layout = "metrics") => ({ layout, fields });
const field = (label, ...path) => ({ label, path });
const FIELDS = (world) => [
  { id: "title", name: "Title", type: "text", primary: true },
  { id: "amount", name: "Amount", type: "number" },
  { id: "links", name: "Links", type: "relation", targetCollectionId: world.id("people") },
  { id: "loose", name: "Loose", type: "relation" },
  { id: "7", name: "Seven", type: "text" },
];
const TOKEN = (name) => `${name}${"t".repeat(43)}`.slice(0, 43);

/** The pages whose newest source shows one widget each, or none. */
const WIDGETS = {
  plain: sources({
    a: { snapshot: { n: 3, list: [1, 2], text: `  ${"é".repeat(70)}` }, widget: widget([]) },
  }),
  values: sources({
    2: { value: null, snapshot: { n: 1.5, list: [1, 2], text: `  ${"é".repeat(70)}`, no: true } },
    a: {
      value: { n: 1.5, list: ["x", " y "], text: `  ${"é".repeat(70)}`, no: true },
      widget: widget([
        field(" Number ", "n"),
        field("Length", "list", "length"),
        field("Item", "list", "1"),
        field("Bad item", "list", "01"),
        field("Text", "text"),
        field("Not shown", "no"),
      ]),
    },
  }),
  live: sources({
    a: {
      snapshot: { total: 1e21 },
      live: { tool: " github.list ", args: { b: 1, a: ["é", null] }, refreshSeconds: 60 },
      widget: widget([field("Total", "total"), field("Gone", "total", "x")], "list"),
    },
  }),
  "live-long": sources({
    a: {
      live: { tool: "t", args: { a: "x".repeat(8_200) } },
      widget: widget([field("T", "t")]),
    },
  }),
  two: sources({
    a: { widget: widget([field("A", "a")]) },
    b: { widget: widget([field("A", "a")]) },
  }),
  broken: sources("{ not json"),
  listed: sources([1]),
  "one-line": `\uFEFF \n/*\tpage-sources {"a":{"snapshot":[5],"widget":{"layout":"list","fields":[{"label":"A","path":["0"]}]}}}*/`,
  glued: `/* page-sources{"a":{"snapshot":[5],"widget":{"layout":"list","fields":[{"label":"A","path":["0"]}]}}}*/`,
  documented: `/** page-sources\n{"a":{"widget":{"layout":"list","fields":[{"label":"A","path":[]}]}}}\n*/`,
};

export async function seed(world) {
  await world.session("ann-away", "ann", "other");
  await world.session("bob-2", "bob", "org");
  await world.person("unproven", { emailVerified: false });
  await world.bot("bot", "ann");
  await world.bot("stored-bot", "ann", "home", { archivedAt: ago(1) });
  const collection = (name, extra) =>
    world.insert("collections", {
      id: world.id(name),
      spaceId: world.id("home"),
      name: `List ${name}`,
      fields: JSON.stringify(FIELDS(world)),
      views: "[]",
      updatedAt: ago(1),
      ...extra,
    });
  await collection("deals");
  await collection("people", { memberUserId: world.id("ann") });
  await collection("bobs", { memberUserId: world.id("bob") });
  await collection("old", { archivedAt: ago(1) });
  const record = (name, list, values, extra) =>
    world.insert("collection_records", {
      id: world.id(name),
      spaceId: world.id("home"),
      collectionId: world.id(list),
      values: JSON.stringify(values),
      createdAt: ago(3),
      updatedAt: ago(1),
      ...extra,
    });
  await record("deal", "deals", { title: "Deal", amount: 2, 7: "seven", links: ["x"], more: 1 });
  await record("deal-2", "deals", { title: "Tied" });
  await record("deal-gone", "deals", { title: "Gone" }, { archivedAt: ago(1) });
  await record("person", "people", { title: "Person" });
  await record("person-gone", "people", { title: "Gone" }, { archivedAt: ago(1) });
  for (const to of ["person", "person-gone"])
    for (const fieldId of ["links", "loose"])
      await world.insert("collection_record_relations", {
        spaceId: world.id("home"),
        fromRecordId: world.id("deal"),
        fieldId,
        toRecordId: world.id(to),
      });
  await world.owner.query(
    `INSERT INTO "collection_records" ("id", "spaceId", "collectionId", "values", "createdAt", "updatedAt")
     SELECT $1 || lpad(n::text, 4, '0'), $2, $3, jsonb_build_object('title', n), $4::timestamp + n / 2 * interval '1 second', now()
     FROM generate_series(1, 501) AS n`,
    [world.id("many-"), world.id("home"), world.id("people"), ago(9)],
  );

  let made = 0;
  const page = async (name, extra = {}, versions = ["export default () => null;"]) => {
    made += 1;
    await world.insert("pages", {
      id: world.id(name),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      title: `Page ${name}`,
      currentVersion: versions.length,
      createdAt: ago(5),
      updatedAt: new Date(NOW - 2 * DAY + Math.floor(made / 2)),
      ...extra,
    });
    for (const [index, version] of versions.entries()) {
      const { source = version, ...more } = typeof version === "string" ? {} : version;
      await world.insert("page_versions", {
        id: world.id(`${name}-v${index + 1}`),
        pageId: world.id(name),
        version: index + 1,
        title: `Then ${name} ${index + 1}`,
        source,
        code: `code ${index + 1}`,
        createdAt: ago(5 - index),
        ...more,
      });
    }
  };
  const secret = (name, ciphertext) =>
    world.insert("secrets", {
      id: world.id(name),
      userId: world.id("ann"),
      spaceId: world.id("home"),
      kind: "page_share",
      ciphertext,
      createdAt: ago(1),
    });
  for (const [name, source] of Object.entries(WIDGETS)) await page(`w-${name}`, {}, [source]);
  await page("main", { botId: world.id("bot"), icon: "chart", iconColor: "blue" }, [
    { images: JSON.stringify({ a: "image-1" }), abilities: ["notify", "unknown", "ask"] },
    { images: "[1]", abilities: ["ask"] },
  ]);
  await page("retired", { botId: world.id("stored-bot"), iconColor: "plaid", visibility: "odd" });
  await page("bobs", { userId: world.id("bob") });
  await page("away", { spaceId: world.id("away") });
  await page("50%_off", { title: "50%_off Éclair ﬁn — Ⅷ!" });
  const binding = (list, more) => ({ collection: world.id(list), ...more });
  await page(
    "lists",
    { visibility: "people", botId: world.id("bot"), memberUserId: world.id("ann") },
    [
      sources({
        deals: binding("deals", { allow: ["create", "update", "delete"] }),
        people: binding("people", {
          allow: ["create", "update", "delete"],
          fields: ["title", "7"],
        }),
        10: binding("people", { allow: ["update"] }),
        bobs: binding("bobs"),
        old: binding("old"),
      }),
    ],
  );
  await page("space-lists", { visibility: "people" }, [
    sources({
      deals: binding("deals", {
        allow: ["update", "create", "delete"],
        fields: ["title", "links"],
      }),
      people: binding("people"),
    }),
  ]);
  await page("bad-lists", {}, [sources({ a: binding("deals", { more: 1 }) })]);
  await page("many-lists", {}, [
    sources(Object.fromEntries(Array.from({ length: 9 }, (_, n) => [`s${n}`, binding("deals")]))),
  ]);
  await page("long-list", {}, [sources({ ["x".repeat(65)]: binding("deals") })]);
  await secret("secret-unread", "v2:AAAA");
  await page("unread", {
    visibility: "link",
    shareSecretId: world.id("secret-unread"),
    shareTokenHash: TOKEN(world.id("u")),
  });
  await page("lost", { visibility: "link", shareTokenHash: TOKEN(world.id("l")) });
  await page("shared", { visibility: "people", spaceAccess: "odd", spaceFirstVersion: 1 }, [
    "one",
    "two",
    "three",
  ]);
  const grant = (name, pageName, person, extra) =>
    world.insert("page_grants", {
      id: world.id(name),
      pageId: world.id(pageName),
      userId: person && world.id(person),
      recipientEmail: `${world.id(person ?? name)}@example.com`,
      bound: Boolean(person),
      firstVersion: 1,
      ...extra,
    });
  await page("named", { visibility: "people", botId: world.id("bot") }, ["one", "two", "three"]);
  await grant("grant-cat", "named", "cat", { firstVersion: 2, access: "edit" });
  await grant("grant-gone", "named", "gone");
  await grant("grant-unproven", "named", "unproven");
  await grant("grant-lost", "named", null, { bound: true, firstVersion: 2 });
  await grant("grant-both", "shared", "bob", { firstVersion: 2, access: "edit" });
  await grant("grant-lists", "space-lists", "cat", { access: "edit" });
  await grant("grant-own-lists", "lists", "cat", { access: "edit" });
  await page("full", { visibility: "people" });
  await world.owner.query(
    `INSERT INTO "page_grants" ("id", "pageId", "recipientEmail", "firstVersion")
     SELECT $1 || n, $1, n || '@example.com', 1 FROM generate_series(1, 50) AS n`,
    [world.id("full")],
  );
  const comment = (name, extra) =>
    world.insert("page_comments", {
      id: world.id(name),
      pageId: world.id("named"),
      authorId: world.id("cat"),
      version: 3,
      section: "Top",
      body: name,
      createdAt: ago(2),
      ...extra,
    });
  const requests = {
    late: { createdAt: ago(1) },
    waiting: { createdAt: new Date() },
    held: { createdAt: new Date(), grantId: world.id("grant-cat"), status: "ready" },
    void: { createdAt: new Date(), grantId: world.id("grant-gone"), draftCode: "c" },
    done: { grantId: "gone", status: "published", resultVersion: 3 },
  };
  for (const [name, extra] of Object.entries(requests)) {
    await comment(`comment-${name}`, { sectionOccurrence: name === "late" ? 0 : null });
    if (name === "held")
      await world.insert("page_revision_requests", {
        id: world.id("request-first"),
        commentId: world.id("comment-held"),
        requesterId: world.id("cat"),
        status: "failed",
        createdAt: ago(1),
      });
    await world.insert("page_revision_requests", {
      id: world.id(`request-${name}`),
      commentId: world.id(`comment-${name}`),
      requesterId: world.id("cat"),
      createdAt: ago(1),
      ...extra,
    });
  }
  await comment("comment-early", { version: 1, authorId: world.id("ann") });
  await comment("comment-anonymous", { authorId: null, resolvedAt: ago(1) });
  await world.owner.query(
    `INSERT INTO "page_comments" ("id", "pageId", "authorId", "version", "section", "body", "createdAt")
     SELECT $1 || n, $2, $3, 2, 'Many', 'Body ' || n, $4::timestamp - n * interval '1 second'
     FROM generate_series(10, 50) AS n`,
    [world.id("many-"), world.id("named"), world.id("ann"), ago(3)],
  );
  await world.insert("page_reader_states", {
    id: world.id("state-main"),
    pageId: world.id("main"),
    userId: world.id("ann"),
    spaceId: world.id("home"),
    values: JSON.stringify([
      ["b", 1],
      ["10", { x: [1] }],
      ["2", null],
    ]),
    updatedAt: ago(1),
  });
  await world.insert("page_reader_states", {
    id: world.id("state-broken"),
    pageId: world.id("named"),
    userId: world.id("cat"),
    spaceId: world.id("home"),
    values: JSON.stringify({ a: 1 }),
    updatedAt: ago(1),
  });
  await world.insert("page_apps", {
    id: world.id("app"),
    pageId: world.id("main"),
    userId: world.id("ann"),
    spaceId: world.id("home"),
    tokenHash: TOKEN(world.id("a")),
  });
  for (const [index, name] of ["w-two", "main", "w-live"].entries())
    await world.insert("sidebar_pins", {
      id: world.id(`pin-${name}`),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      pageId: world.id(name),
      position: index > 1 ? 1.5 : index + 0.5,
      createdAt: ago(1),
    });
}

/** Names the world's own rows in what a step is given. */
const NAMED = ["pageId", "botId", "groupId", "grantId", "commentId", "recordId", "appId"];
const at = (call, as, input = {}, extra = {}) => ({
  call,
  as,
  name: `${call} ${as} ${JSON.stringify(input).slice(0, 110)}`,
  input: (world) => {
    const named = (value) =>
      Object.fromEntries(
        Object.entries(value).map(([key, value]) => [
          key,
          NAMED.includes(key)
            ? (world.saved[value] ?? world.id(value))
            : key === "change"
              ? named(value)
              : key === "cursor" && value.of
                ? value.of(world)
                : key === "email" && !value.includes("@")
                  ? `${world.id(value)}@example.com`
                  : value,
        ]),
      );
    return named(input);
  },
  ...extra,
});
const page = (call, as, pageId, input = {}, extra = {}) =>
  at(`pages/${call}`, as, { pageId, ...input }, extra);
const review = (call, as, pageId, input = {}, extra = {}) =>
  at(`pageReviews/${call}`, as, { pageId, ...input }, extra);
const list = (input, extra) => at("pages/list", "ann", input, extra);
const cursor = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
const keepCursor = (world, answer) => {
  world.saved.cursor = answer?.nextCursor;
};
const next = { of: (world) => world.saved.cursor };
const read = (as, pageId, sourceId, input = {}, extra = {}) =>
  page("readCollection", as, pageId, { sourceId, ...input }, extra);
const change = (as, pageId, sourceId, change, extra = {}) =>
  page("writeCollection", as, pageId, { sourceId, change }, extra);
const sql =
  (text, ...names) =>
  (world) =>
    world.owner.query(
      text,
      names.map((name) => world.id(name)),
    );
const SUBMISSIONS = [1, 2, 3].map((n) => `00000000-0000-4000-8000-00000000000${n}`);
const comment = (as, submissionId, input = {}, extra = {}) =>
  review(
    "comment",
    as,
    "named",
    { submissionId, version: 3, section: " Top ", body: "Hi", ...input },
    extra,
  );

export const steps = [
  list({}, { save: keepCursor }),
  list({ limit: 2 }, { save: keepCursor }),
  list({ limit: 2, cursor: next }, { save: keepCursor }),
  list({ limit: 3, cursor: next }, { save: keepCursor }),
  list({ limit: 60, cursor: next }),
  list({ botId: "bot" }),
  list({ groupId: "group" }),
  list({ botId: "bot", groupId: "group" }),
  list({ query: "50%_OFF" }),
  list({ query: "\\" }),
  list({ query: "a\0b" }),
  at("pages/list", "bob"),
  at("pages/list", "ann-away"),
  ...[
    "nonsense",
    cursor(null),
    cursor({ id: "x" }),
    cursor({ id: "a\0", updatedAt: ago(1) }),
    cursor({ id: "x", updatedAt: "never" }),
    cursor({ id: "x", updatedAt: ago(1), pin: null }),
    cursor({ id: "x", updatedAt: ago(1), pin: { id: "p", position: "1", createdAt: ago(1) } }),
    cursor({ id: "x", updatedAt: ago(1), pin: { id: "p", position: 1, createdAt: ago(1) } }),
    cursor({ id: "x", updatedAt: ago(1) }),
  ].map((cursor) => list({ cursor })),

  ...Object.keys(WIDGETS).map((name) => page("get", "ann", `w-${name}`)),
  page("get", "ann", "main"),
  page("get", "ann", "main", { version: 1 }),
  page("get", "ann", "main", { version: 2, link: true }),
  page("get", "ann", "main", { version: 9 }),
  ...[
    "lists",
    "space-lists",
    "bad-lists",
    "many-lists",
    "long-list",
    "unread",
    "lost",
    "shared",
  ].map((name) => page("get", "ann", name, { link: true })),
  page("get", "ann", "unread"),
  page("get", "ann", "bobs"),
  page("get", "ann", "away"),
  page("get", "ann-away", "away", { link: true }),
  page("get", "bob", "shared"),

  page("rename", "ann", "main", { title: "  New\n\u202Ename  " }),
  page("rename", "ann", "shared", { title: "Shared page" }),
  page("rename", "ann", "bobs", { title: "Mine" }),
  page("rename", "ann", "missing", { title: "Mine" }),

  page("pin", "ann", "main", { pinned: true, destination: "chat" }),
  page("pin", "ann", "main", { pinned: true, destination: "chat" }),
  page("pin", "ann", "retired", { pinned: true, destination: "chat" }),
  page("pin", "ann", "w-plain", { pinned: true, destination: "chat" }),
  page("pin", "ann", "w-plain", { pinned: false, destination: "chat" }),
  at("pages/chatPins", "ann", { botId: "bot" }),
  at("pages/chatPins", "ann", { groupId: "group", botId: "bot" }),
  at("pages/chatPins", "ann"),
  at("pages/chatPins", "bob", { botId: "bot" }),
  page("pin", "ann", "main", { pinned: false, destination: "chat" }),
  page("pin", "ann", "main", { pinned: true }),
  page("pin", "ann", "shared", { pinned: true }),
  page("pin", "ann", "shared", { pinned: false, destination: "sidebar" }),
  page("pin", "ann", "shared", { pinned: false }),
  page("pin", "ann", "bobs", { pinned: true }),
  page(
    "pin",
    "bob",
    "bobs",
    { pinned: true },
    {
      name: "a full sidebar",
      before: async (world) => {
        await world.owner.query(
          `INSERT INTO "pages" ("id", "spaceId", "userId", "title") SELECT $1 || n, $2, $3, 'P' FROM generate_series(1, 200) AS n`,
          [world.id("fill-"), world.id("home"), world.id("bob")],
        );
        await world.owner.query(
          `INSERT INTO "sidebar_pins" ("id", "spaceId", "userId", "pageId", "position") SELECT "id", "spaceId", "userId", "id", 1 FROM "pages" WHERE "id" LIKE $1`,
          [`${world.id("fill-")}%`],
        );
      },
    },
  ),
  page(
    "pin",
    "bob",
    "bobs",
    { pinned: false },
    { before: sql(`DELETE FROM "pages" WHERE "id" LIKE $1 || '%'`, "fill-") },
  ),

  page("setVisibility", "ann", "50%_off", { visibility: "link" }),
  page("setVisibility", "ann", "50%_off", { visibility: "link" }),
  page("get", "ann", "50%_off", { link: true }),
  page("setVisibility", "ann", "50%_off", { visibility: "people", spaceAccess: "edit" }),
  page("get", "ann", "50%_off", { link: true }),
  page("setVisibility", "ann", "50%_off", { visibility: "people", spaceAccess: "view" }),
  page("setVisibility", "ann", "50%_off", { visibility: "people" }),
  page("setVisibility", "ann", "50%_off", { visibility: "private", spaceAccess: "view" }),
  page("setVisibility", "ann", "unread", { visibility: "link" }),
  page("setVisibility", "ann", "lost", { visibility: "link" }),
  page("setVisibility", "ann", "lost", { visibility: "private" }),
  page("setVisibility", "ann", "lists", { visibility: "link" }),
  page("setVisibility", "ann", "bobs", { visibility: "link" }),
  page("setVisibility", "ann", "missing", { visibility: "private" }),

  ...["ann", "bob", "cat"].map((as) => at("pageReviews/list", as)),
  at("pageReviews/list", "bob", { cursor: "zzz" }),
  at("pageReviews/list", "bob", { cursor: "0" }),
  ...["ann", "bob", "cat", "ann-away"].flatMap((as) => [
    review("get", as, "named"),
    review("get", as, "named", { version: 1 }),
    review("get", as, "named", { version: 2 }),
    review("get", as, "shared"),
    review("get", as, "shared", { version: 1 }),
  ]),
  review("get", "ann", "named", { version: 4 }),
  review("get", "ann", "main"),
  review("get", "bob", "main"),
  ...["ann", "bob", "cat"].map((as) => review("grants", as, "named")),
  review("grants", "ann", "main"),

  review("grant", "ann", "main", { email: "bob" }),
  review("grant", "ann", "named", { email: "bob" }),
  review("grant", "ann", "named", { email: "bob", access: "edit" }),
  review("grant", "ann", "named", { email: "BOB" }),
  review("grant", "ann", "named", { email: "ann", access: "view" }),
  review("grant", "ann", "named", { email: "nobody@example.com" }),
  review("grant", "ann", "named", { email: "gone" }),
  review("grant", "bob", "named", { email: "cat" }),
  review("grant", "ann", "full", { email: "cat" }),
  review("grant", "ann", "full", { email: "1@example.com", access: "edit" }),
  review(
    "grant",
    "ann",
    "named",
    { email: "grant-lost" },
    {
      name: "an address of a new account",
      before: async (world) => {
        await world.person("grant-lost");
        await world.owner.query(
          `UPDATE "page_revision_requests" SET "grantId" = $1 WHERE "id" = $2`,
          [world.id("grant-lost"), world.id("request-waiting")],
        );
      },
    },
  ),
  review("grant", "ann", "named", { email: "grant_lost" }, { name: "an address like another's" }),
  review("grant", "ann", "space-lists", { email: "cat" }),
  review("grant", "ann", "lists", { email: "nobody@example.com" }),
  review(
    "grant",
    "ann",
    "space-lists",
    { email: "bob" },
    {
      name: "outside sharing of an owner",
      before: sql(`UPDATE "space_members" SET "role" = 'admin, owner' WHERE "id" = $1`, "home-ann"),
    },
  ),
  review("grant", "ann", "space-lists", { email: "cat" }),
  review("grants", "ann", "named"),
  review("grants", "ann", "space-lists"),

  review("comments", "ann", "named", {}, { save: keepCursor }),
  review("comments", "ann", "named", { cursor: next }),
  review("comments", "cat", "named", {}, { save: keepCursor }),
  review("comments", "cat", "named", { cursor: next }),
  review("comments", "cat", "named", { cursor: { of: (world) => world.id("comment-early") } }),
  review("comments", "ann", "main"),
  review("comments", "ann-away", "named"),

  comment("cat", SUBMISSIONS[0], { sectionOccurrence: 2 }),
  comment("cat", SUBMISSIONS[0], { sectionOccurrence: 2 }),
  comment("cat", SUBMISSIONS[0]),
  comment("bob", SUBMISSIONS[0], {}, { save: (world, it) => (world.saved.said = it.id) }),
  comment("ann", SUBMISSIONS[1], { version: 2 }),
  comment("ann-away", SUBMISSIONS[1]),
  comment(
    "bob",
    SUBMISSIONS[2],
    { body: "One too many" },
    {
      before: async (world) =>
        world.owner.query(
          `INSERT INTO "page_comments" ("id", "pageId", "authorId", "version", "section", "body")
         SELECT $1 || n, $2, $3, 1, 'Flood', 'x' FROM generate_series(1, 29) AS n`,
          [world.id("flood-"), world.id("named"), world.id("bob")],
        ),
    },
  ),
  comment("ann", SUBMISSIONS[2]),
  review("resolve", "bob", "named", { commentId: "said", resolved: true }),
  review("resolve", "bob", "named", { commentId: "said", resolved: true }),
  review("resolve", "bob", "named", { commentId: "said", resolved: false }),
  review("resolve", "bob", "named", { commentId: "comment-held", resolved: true }),
  review("resolve", "cat", "named", { commentId: "comment-held", resolved: true }),
  review("resolve", "ann", "named", { commentId: "comment-void", resolved: true }),
  review("resolve", "ann", "named", { commentId: "comment-early", resolved: true }),
  review("resolve", "ann", "named", { commentId: "missing", resolved: true }),
  review("resolve", "ann", "main", { commentId: "said", resolved: true }),

  review("saveState", "ann", "main", { values: { b: 2, 3: "x" } }),
  review("saveState", "ann", "main", { values: { b: 2 } }),
  page("get", "ann", "main", {}, { crossed: true }),
  page("get", "ann", "main"),
  review("saveState", "cat", "named", { values: { a: { nested: [1.5, null, "é"] } } }),
  review("get", "cat", "named", {}, { crossed: true }),
  review("get", "cat", "named"),
  review("saveState", "bob", "named", { values: {} }),
  review("saveState", "bob", "named", {
    values: Object.fromEntries(Array.from({ length: 100 }, (_, n) => [`k${n}`, n])),
  }),
  review("saveState", "bob", "named", { values: { more: "y".repeat(65_000) } }),
  review("get", "bob", "named", {}, { crossed: true }),
  review("get", "bob", "named"),
  review("saveState", "bob", "main", { values: { a: 1 } }),
  review("saveState", "ann", "main", { values: { "bad key": 1 } }),

  read("ann", "lists", "deals"),
  read("ann", "lists", "people", {}, { save: keepCursor }),
  read("ann", "lists", "people", { cursor: next }),
  read("ann", "lists", "10", { cursor: next }),
  ...["bobs", "old", "missing"].map((source) => read("ann", "lists", source)),
  ...["bad", "_", `never_${1}`, `${ago(1).toISOString()}`].map((cursor) =>
    read("ann", "lists", "deals", { cursor }),
  ),
  read("cat", "lists", "deals"),
  read("cat", "lists", "people"),
  read("bob", "lists", "deals"),
  read("cat", "space-lists", "deals"),
  read("cat", "space-lists", "people"),
  read("ann", "bad-lists", "a"),
  read("ann", "main", "a"),
  read(
    "cat",
    "space-lists",
    "deals",
    {},
    {
      name: "a list shared by an owner no more",
      before: sql(`UPDATE "space_members" SET "role" = 'member' WHERE "id" = $1`, "home-ann"),
    },
  ),
  read("bob", "space-lists", "deals"),

  change("ann", "lists", "deals", { kind: "delete", recordId: "deal" }),
  change(
    "cat",
    "lists",
    "people",
    {
      kind: "create",
      clientNonce: "nonce-0001",
      values: { title: "New", 7: "S" },
    },
    { save: (world, it) => (world.saved.added = it.record?.id) },
  ),
  change("cat", "lists", "people", {
    kind: "create",
    clientNonce: "nonce-0001",
    values: { title: "Again" },
  }),
  read("ann", "lists", "people", {}, { crossed: true }),
  read("ann", "lists", "people"),
  change("cat", "lists", "people", {
    kind: "create",
    clientNonce: "nonce-0002",
    values: { amount: 1 },
  }),
  change("cat", "lists", "10", {
    kind: "create",
    clientNonce: "nonce-0002",
    values: { title: "No" },
  }),
  change("cat", "lists", "10", {
    kind: "update",
    recordId: "added",
    values: { amount: 7, title: "Changed" },
  }),
  change("cat", "lists", "10", { kind: "update", recordId: "added", values: { loose: [] } }),
  change("cat", "lists", "10", { kind: "update", recordId: "added", values: { amount: "x" } }),
  change("cat", "lists", "10", { kind: "update", recordId: "missing", values: { amount: 1 } }),
  change("cat", "lists", "people", { kind: "delete", recordId: "added" }),
  change("cat", "lists", "people", { kind: "restore", recordId: "added" }),
  change("cat", "lists", "people", { kind: "delete", recordId: "deal" }),
  change("cat", "lists", "10", { kind: "restore", recordId: "added" }),
  change("bob", "space-lists", "deals", { kind: "delete", recordId: "deal" }),
  change(
    "ann",
    "space-lists",
    "deals",
    {
      kind: "update",
      recordId: "deal",
      values: { links: ["x"] },
    },
    { name: "a link to a private list" },
  ),
  change("ann", "space-lists", "deals", {
    kind: "create",
    clientNonce: "nonce-0003",
    values: { title: "By the owner" },
  }),
  change("ann", "space-lists", "deals", { kind: "delete", recordId: "deal-2" }),

  review("revoke", "ann", "named", { grantId: "grant-cat" }),
  review("revoke", "ann", "named", { grantId: "grant-cat" }),
  review("revoke", "ann", "main", { grantId: "grant-both" }),
  review("revoke", "bob", "named", { grantId: "grant-gone" }),
  review("get", "cat", "named"),
  page("setVisibility", "ann", "named", { visibility: "private" }),
  page("setVisibility", "ann", "shared", { visibility: "link" }),

  at(
    "pageApps/install",
    "ann",
    { pageId: "main", abilities: ["ask", "notify"] },
    {
      save: (world, app) => (world.saved.installed = app.appId),
    },
  ),
  at("pageApps/install", "bob", { pageId: "main", abilities: [] }),
  at("pageApps/install", "bob-2", { pageId: "bobs", abilities: ["notify"] }),
  at("pageApps/remove", "bob", { appId: "app" }),
  at("pageApps/remove", "ann", { appId: "app" }),
  at(
    "pageApps/install",
    "ann",
    { pageId: "main", abilities: [] },
    {
      name: "too many apps",
      before: (world) =>
        world.owner.query(
          `INSERT INTO "page_apps" ("id", "pageId", "userId", "spaceId", "tokenHash")
         SELECT $1 || n, $2, $3, $4, $1 || n FROM generate_series(1, 49) AS n`,
          [world.id("apps-"), world.id("main"), world.id("ann"), world.id("home")],
        ),
    },
  ),
];
export const tables = [
  ...["pages", "page_grants", "page_comments", "page_revision_requests", "page_reader_states"],
  ...["page_apps", "secrets", "sidebar_pins", "collection_records", "collection_record_relations"],
  "audit_events",
];
export const queries = {
  jobs: `SELECT jsonb_build_object('name', task.identifier, 'attempts', job.max_attempts,
      'queue', job.job_queue_id, 'minutes', round(extract(epoch from job.run_at - now()) / 60),
      'traced', job.payload #> '{__rakazoLog,correlation,parentSpanId}' IS NOT NULL,
      'payload', job.payload::jsonb #- '{__rakazoLog,correlation,parentSpanId}') AS row
    FROM graphile_worker._private_jobs AS job
    JOIN graphile_worker._private_tasks AS task ON task.id = job.task_id
    JOIN "page_apps" AS app ON job.key = 'page-app-unused:' || app."id" WHERE app."userId" LIKE $1`,
};
