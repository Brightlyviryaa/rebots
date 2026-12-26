// Logins whose values stay with a password manager that a member runs: connecting one, and what
// each vault shows of it. The provider is the fake proxy's.
import { randomBytes } from "node:crypto";
import { asked, becomes, paste, WAYS } from "../login-gateway.mjs";
import { ago } from "../world.mjs";
import { opened, stored } from "./vault.mjs";

const GATEWAY = "http://gateway.example:8080";
const PASSWORDS = "https://passwords.example";

export const settings = {
  RAKAZO_CREDENTIAL_PROVIDER_ORIGINS: [
    `${GATEWAY}/, HTTPS://Passwords.example:443 ${PASSWORDS},,`,
    `https://theirs.example@nobody+else https://deep.example/path\tnowhere`,
    `https://me@named.example ${GATEWAY}@nobody ftp://files.example`,
  ].join("\n"),
};

const LOGIN = { type: "login" };
const field = (label, hidden = false) => ({ label, hidden });
const FIELDS = [field("Email"), field("Password", true)];
const item = (id, title, urls, extra) => ({
  ...{ id, title, urls, fields: FIELDS, revision: 1 },
  ...extra,
});
const site = (name) => `https://${name}.example`;
const BANK = item("bank", " My Bank ", [`${site("bank")}/login?a=b`, `${site("pay")}:8443/`]);
const FIRST = [
  BANK,
  item("coded", "Mail", ["http://mail.example", "nothing", site("www.mail")], { code: true }),
  item("untitled", "  ", [`${site("www.shop")}:81/x`]),
  item("long", "Ä".repeat(150), [site("long")]),
  item("twin", "My Bank", [site("bank"), site("bank")]),
  item("plain", "No site", ["http://plain.example"]),
  item("nowhere", "None", []),
];
/** What no list may name. */
const WRONG = [
  ...[1, null, {}, [], item("", "t", []), item("a b", "t", []), item("a".repeat(129), "t", [])],
  ...[item("a", "t".repeat(201), []), item("a", "t", Array(21).fill("x")), item("a", "t", [1])],
  item("a", "t", ["x".repeat(2049)]),
  ...[
    [],
    Array(9).fill(field("a")),
    [field("a"), field(" A ")],
    [field(" ")],
    [{ label: "a" }],
  ].map((fields) => item("a", "t", [], { fields })),
  item("a", "t", [], { fields: [{ ...field("a"), value: "secret" }] }),
  ...[-1, 1.5, "1", undefined].map((revision) => item("a", "t", [], { revision })),
  ...[false, "yes", null].map((code) => item("a", "t", [], { code })),
];

/** Connects someone to a provider that is paired already. */
async function connected(world, name, person, extra = {}, how = {}) {
  const { act = "lists", items = [], days = 2 } = how;
  const id = world.id(`${person}-${name}`);
  const key = randomBytes(32).toString("base64url");
  paste(`ecp1.${id}.${world.id(person)}.${key}`);
  becomes(id, act, items);
  const connection = { v: 1, label: name, origin: GATEWAY, key, createdAt: ago(3).toISOString() };
  await keep(
    world,
    person,
    `credential-provider:${id}`,
    { ...connection, ...extra },
    {
      createdAt: ago(days),
    },
  );
}
/** Puts a row of a provider's state in the place of any other. */
async function keep(world, person, kind, value, { createdAt = ago(2), sealedFor } = {}) {
  const text = typeof value === "string" ? value : JSON.stringify(value);
  const user = world.id(person);
  await world.owner.query(`DELETE FROM "secrets" WHERE "userId" = $1 AND "kind" = $2`, [
    user,
    kind,
  ]);
  const id = randomBytes(12).toString("hex");
  const ciphertext = stored(text, sealedFor ?? id);
  await world.insert("secrets", { id, userId: user, spaceId: null, kind, ciphertext, createdAt });
}
/** What a kind of row holds. */
async function kept(world, person, kind) {
  const { rows } = await world.owner.query(
    `SELECT "id", "ciphertext" FROM "secrets" WHERE "userId" = $1 AND "kind" = $2`,
    [world.id(person), kind],
  );
  return JSON.parse(opened(rows[0].ciphertext, rows[0].id));
}
/** Makes a list as old as one that is asked for again. */
const aged = (person, name) => async (world) => {
  const kind = `credential-provider-catalog:${world.id(`${person}-${name}`)}`;
  const list = await kept(world, person, kind);
  await keep(world, person, kind, { ...list, triedAt: ago(1).toISOString() });
};

export async function seed(world) {
  for (const person of ["dee", "eve", "fay", "gus", "hal", "ivy", "odd.one"]) {
    await world.person(person);
    await world.organization(`org-${person}`, { [person]: "owner" });
    await world.space(`space-${person}`, `org-${person}`, [person], { isDefault: true });
    await world.session(person, person, `org-${person}`);
  }
  await world.space("own", "org", ["ann"]);
  await world.insert("space_setting_overrides", {
    ...{ spaceId: world.id("own"), userId: world.id("ann"), setting: "credentials" },
  });
  // Dee's provider is asked in every way there is, and lists nothing usable.
  await connected(world, "home", "dee");
  // Eve's rows cannot all be used.
  const eve = (days, name, extra, how) => connected(world, name, "eve", extra, { days, ...how });
  await eve(9, "revoked", { revokedAt: ago(1).toISOString() });
  await eve(8, "elsewhere", { origin: "https://theirs.example" });
  await eve(7, "short", { key: "AAAA" });
  await eve(6, "unpaired", { key: undefined, revokedAt: "" });
  await eve(5, "good", {}, { items: [BANK] });
  for (const [name, value] of [
    ["words", "nothing"],
    ["number", 4],
    ["version", { v: 2, label: "a", origin: GATEWAY, createdAt: "x" }],
    ["unnamed", { v: 1, origin: GATEWAY, createdAt: "x" }],
    ["key", { v: 1, label: "a", origin: GATEWAY, createdAt: "x", key: null }],
    ["not an id", { v: 1, label: "a", origin: GATEWAY, createdAt: "x" }],
  ])
    await keep(world, "eve", `credential-provider:${world.id("row")}-${name}`, value);
  await keep(world, "eve", `credential-provider-mirror:`, { mark: 4 });
  const reference = (connection, id, extra) =>
    JSON.stringify({ external: { v: 1, connection, item: id, fields: FIELDS, ...extra } });
  const login = async (person, name, value, extra = {}) => {
    const id = world.id(`login-${person}-${name}`);
    await world.insert("vault_credentials", {
      ...{ id, userId: world.id(person), spaceId: null, name, origin: site("bank"), auth: LOGIN },
      ...{ ciphertext: stored(value, id), createdAt: ago(5), updatedAt: ago(4), ...extra },
    });
  };
  const eves = (name) => world.id(`eve-${name}`);
  const auto = { auto: true };
  await login("eve", "good-auto", reference(eves("good"), "bank", auto));
  await login("eve", "good-gone", reference(eves("good"), "gone", auto));
  await login("eve", "good-moved", reference(eves("good"), "bank", auto), {
    origin: site("another"),
  });
  await login("eve", "good-kept", reference(eves("good"), "gone"), { note: "Mine" });
  await login("eve", "good-coded", reference(eves("good"), "bank", { code: true }));
  await login("eve", "good-renamed", reference(eves("good"), "bank", { fields: [field("Old")] }));
  await login("eve", "elsewhere-auto", reference(eves("elsewhere"), "bank", auto));
  await login("eve", "unknown-auto", reference("nobody", "bank", auto));
  await login("eve", "unknown-kept", reference("nobody", "bank"));
  await login("eve", "malformed", JSON.stringify({ external: { v: 1 } }));
  await login("eve", "typed", JSON.stringify({ fields: [{ ...field("A"), value: "b" }] }));
  await login("eve", "card", "{}", { auth: { type: "card" }, origin: "" });
  await login("eve", "Old Name", reference(eves("good"), "bank"));
  // A vault whose values cannot all be read is not brought in step.
  await connected(world, "home", "fay", {}, { items: [BANK] });
  await login("fay", "fine", reference(world.id("fay-home"), "gone", auto));
  await login("fay", "broken", "", { ciphertext: "v2:broken" });
  // A full one takes no more.
  await connected(world, "home", "gus", {}, { items: [BANK] });
  await world.owner.query(
    `INSERT INTO "vault_credentials" ("id", "userId", "name", "origin", "auth", "ciphertext", "createdAt", "updatedAt")
      SELECT $1 || number, $2, 'many-' || number, '', '{"type":"command"}', 'v2:', $3, $3
      FROM generate_series(1, 1000) AS number`,
    [world.id("many-"), world.id("gus"), ago(4)],
  );
  // One whose state cannot be decrypted.
  await keep(world, "hal", `credential-provider:${world.id("hal-home")}`, "{}", {
    sealedFor: "another",
  });
  await connected(world, "slow", "ivy", {}, { act: "late", items: [BANK] });
}

const DRAWN = /(?<="|ecp1\.)c[\w-]{16}(?="|\.)|(?<=\.)[\w-]{43}(?=")/g;
const at = (path, as, input, { name = "", ...extra } = {}) => ({
  call: path,
  ...{ as, input, drawn: DRAWN, unorderedLog: true },
  name: `${path} ${as} ${name || JSON.stringify(input ?? "").slice(0, 80)}`,
  ...extra,
});
const call = (name) => (as, input, extra) => at(`credentialProviders/${name}`, as, input, extra);
const [status, connect, pair, sync, disconnect, logins, save] = [
  ...["status", "connect", "createPairing", "sync", "disconnect", "logins", "saveLogin"],
].map(call);
/** The connection that a step made, or one by its name. */
const of =
  (name, more = {}) =>
  (world) => ({ connectionId: world.saved[name] ?? world.id(name), ...more });
const inOwn = { headers: (world) => ({ "x-rakazo-space-id": world.id("own") }) };
const acts = (name, act, items) => (world) =>
  becomes(world.saved[name] ?? world.id(name), act, items);
const list = (as, input, extra) => at("vault/list", as, input, extra);
/** What a connection says after each way of answering, which is what it said before. */
const ways = WAYS.flatMap((act) => [
  sync("dee", of("dee-home"), { name: act, before: acts("dee-home", act, []) }),
]);

export const steps = [
  status("bob"),
  status("cat"),
  logins("bob"),
  list("bob", {}),

  // Connecting.
  connect("ann", { label: "", origin: GATEWAY }),
  connect("ann", { label: "x".repeat(65), origin: GATEWAY }),
  connect("ann", { label: "a", origin: GATEWAY, more: 1 }),
  ...[
    ...["", "nowhere", `${GATEWAY}/x`, "http://gateway.example", "https://gateway.example:8080"],
    ...["https://theirs.example", "https://me@named.example", "https://named.example"],
    ...["https://deep.example", "ftp://files.example", `${PASSWORDS}?a`, `${PASSWORDS}/#a`],
  ].map((origin) => connect("ann", { label: "a", origin })),
  connect("odd.one", { label: "a", origin: PASSWORDS }),
  connect(
    "ann",
    { label: "  Home ", origin: " HTTP://GATEWAY.example:8080/? " },
    { save: (world, { id }) => Object.assign(world.saved, { home: id }) },
  ),
  connect(
    "ann",
    { label: "Work", origin: "https://passwords.example:443/" },
    { save: (world, { id }) => Object.assign(world.saved, { work: id }) },
  ),
  connect("ann", { label: "Third", origin: PASSWORDS }),
  connect("ann", { label: "Third", origin: "nowhere" }),
  status("ann"),
  status("bob", undefined, { name: "after ann's" }),
  sync("ann", of("home"), { name: "unpaired" }),
  sync("ann", { connectionId: "missing" }),
  sync("ann", { connectionId: "not an id" }),
  sync("bob", of("home"), { name: "somebody else's" }),

  // Pairing.
  pair("ann", of("home"), { name: "unconfirmed" }),
  pair("ann", { connectionId: "missing" }, { name: "missing, unconfirmed" }),
  pair("ann", of("home"), {
    name: "once confirmed",
    before: (world) => world.confirm("ann", "ann", ago(-1)),
    save: (_, { pairing }) => becomes(paste(pairing), "lists", FIRST),
  }),
  pair("ann", { connectionId: "missing" }),
  pair("bob", of("home"), { name: "somebody else's, unconfirmed" }),
  sync("ann", of("work"), { name: "the other, unpaired" }),

  // What a vault shows of it.
  logins("ann", undefined, { name: "for the first time" }),
  status("ann", undefined, { name: "once paired" }),
  list("ann", {}, { name: "with a provider" }),
  logins("ann", { scope: "space" }),
  logins("ann", {}, inOwn),
  list("ann", {}, { ...inOwn, name: "of its own Space" }),
  logins("ann", { scope: "account" }, inOwn),
  sync("ann", of("home"), { name: "again" }),
  sync("ann", of("home"), {
    name: "with changes",
    before: acts("home", "takes logins", [
      item("bank", "Renamed", [site("bank")], { code: true, fields: [field("User")] }),
      item("untitled", "", [site("elsewhere")]),
      item("new", "Mail", [site("new")]),
      item("new", "Mail", [site("new")]),
      ...WRONG,
      item("fine", "", [`${site("fine")}:8443`], { more: 1 }),
    ]),
  }),
  logins("ann", {}, { name: "after the changes" }),
  list("ann", {}, { name: "after the changes" }),
  logins("ann", {}, { ...inOwn, name: "of its own Space after the changes" }),

  // Saving one.
  save("ann", {}),
  save("ann", of("home"), { name: "without an item" }),
  save("ann", of("home", { itemId: "bank" }), { name: "without a site" }),
  save("ann", of("home", { itemId: "bank", site: "" }), { name: "with an empty site" }),
  save("ann", { connectionId: "missing", itemId: "bank", site: site("bank") }),
  save("ann", of("work", { itemId: "bank", site: site("bank") }), { name: "of no list" }),
  save("ann", of("home", { itemId: "gone", site: site("bank") }), { name: "of no item" }),
  ...["nowhere", "http://bank.example", site("other"), "https://"].map((where) =>
    save("ann", of("home", { itemId: "bank", site: where }), { name: `at ${where}` }),
  ),
  save("ann", of("home", { itemId: "bank", site: `${site("bank")}/x?y` }), { name: "at a page" }),
  save("ann", of("home", { itemId: "bank", site: site("bank"), title: "", note: " For me " }), {
    name: "without a title",
  }),
  save("ann", of("home", { itemId: "bank", site: site("bank"), title: "Mine \u202e" }), {
    ...inOwn,
    name: "in its own Space",
  }),
  save("ann", of("home", { itemId: "bank", site: site("bank"), scope: "space" }), {
    name: "in a vault that is not used",
  }),
  save("ann", of("home", { itemId: "bank", site: site("bank"), title: "x".repeat(121) }), {
    name: "with a long title",
  }),
  save("ann", { name: "gone" }),
  save("ann", { name: "Not A Name" }),
  save("ann", { name: "mail", title: "Mail" }),
  save("ann", { name: "mail", title: "My mail", note: "At work" }),
  save("ann", { name: "mail", note: "At home", connectionId: "missing", itemId: "x", site: "x" }),
  save("ann", { name: "mail-2", note: "" }),
  save("ann", { name: "mail-2", note: "Kept" }),
  logins("ann", {}, { name: "after saving" }),

  // Its values are never typed over.
  at("vault/put", "ann", {
    destination: { name: "mail", origin: site("new"), auth: LOGIN },
    value: JSON.stringify({ fields: [{ ...field("A"), value: "b" }] }),
  }),
  at("vault/put", "ann", {
    destination: { name: "mail", origin: site("new"), auth: LOGIN },
    title: "Typed title",
    policy: "ask",
  }),
  at("vault/put", "ann", {
    destination: { name: "typed", origin: site("new"), auth: LOGIN },
    value: JSON.stringify({ fields: [{ ...field("A"), value: "b" }] }),
  }),
  save("ann", { name: "typed", title: "x" }),
  at("vault/remove", "ann", { name: "fine" }),
  sync("ann", of("home"), { name: "after one was removed" }),
  sync("ann", of("home"), {
    name: "without any item",
    before: acts("home", "lists", []),
  }),
  logins("ann", {}, { name: "without any item" }),
  save("ann", { name: "mail", title: "Still here" }),

  // Reads ask again only once a list is old, and never wait for long.
  ...[
    ["ivy", "slow", "for the first time", acts("ivy-slow", "late"), 1_800],
    ["ivy", "slow", "after its answer"],
    ["ivy", "slow", "with another list", acts("ivy-slow", "lists", FIRST)],
    ["ivy", "slow", "once it is old", aged("ivy", "slow")],
    [
      ...["ivy", "slow", "old and down"],
      async (world) => {
        await aged("ivy", "slow")(world);
        acts("ivy-slow", "is down")(world);
      },
    ],
    ["ivy", "slow", "just after it was down"],
    [
      ...["ivy", "slow", "old and late"],
      async (world) => {
        await aged("ivy", "slow")(world);
        acts("ivy-slow", "late", [BANK])(world);
      },
      1_800,
    ],
    ["ivy", "slow", "after it was late"],
  ].flatMap(([as, , name, before, goesOn]) => [
    list(as, {}, { name, ...(before && { before }), ...(goesOn && { goesOn }) }),
  ]),
  status("ivy"),

  // What cannot be used.
  status("eve"),
  logins("eve"),
  list("eve", {}),
  ...["revoked", "elsewhere", "short", "unpaired"].flatMap((name) => [
    sync("eve", of(`eve-${name}`), { name }),
    save("eve", of(`eve-${name}`, { itemId: "bank", site: site("bank") }), { name }),
  ]),
  ...["revoked", "elsewhere"].map((name) =>
    pair("eve", of(`eve-${name}`), {
      name,
      before: (world) => world.confirm("eve", "eve", ago(-1), { id: world.id(`confirms-${name}`) }),
    }),
  ),
  ...["good-auto", "malformed", "typed", "card", "elsewhere-auto", "unknown-kept"].map((name) =>
    save("eve", { name, title: "Changed" }),
  ),
  connect("eve", { label: "One more", origin: GATEWAY }),
  status("fay"),
  logins("fay"),
  sync("fay", of("fay-home"), { name: "into a vault that cannot be read" }),
  disconnect("fay", of("fay-home"), { name: "with one that cannot be read" }),
  status("gus"),
  save("gus", of("gus-home", { itemId: "bank", site: site("bank") }), {
    name: "into a full vault",
  }),
  status("hal"),
  logins("hal"),
  list("hal", {}),
  sync("hal", of("hal-home"), { name: "what cannot be decrypted" }),

  // Every way in which a provider answers.
  sync("dee", of("dee-home"), {
    name: "with a list",
    before: acts("dee-home", "lists", [BANK]),
  }),
  ...ways,
  status("dee", undefined, { name: "after all of them" }),

  // While another process does it.
  ...[
    [
      "credential-provider-catalog",
      "dee-home",
      sync("dee", of("dee-home"), { name: "while read" }),
    ],
    ["credential-provider-mirror", undefined, sync("dee", of("dee-home"), { name: "while kept" })],
  ].map(([lease, connection, step]) => ({
    ...step,
    before: async (world) => {
      acts("dee-home", "lists", connection ? [BANK] : [BANK, item("b", "B", [site("b")])])(world);
      const about = connection ? world.id(connection) : "account";
      const key = `${lease}:${world.id("dee")}:${about}`;
      await world.insert("leases", { key, fence: 7, expiresAt: ago(-1) });
      world.saved.lease = key;
    },
    leaves: (world) =>
      world.owner.query(`DELETE FROM "leases" WHERE "key" = $1`, [world.saved.lease]),
  })),
  list("dee", {}, { name: "after both" }),

  // Pairing again, and leaving.
  pair("ann", of("home"), {
    name: "again",
    save: (_, { pairing }) => becomes(paste(pairing), "lists", [BANK]),
  }),
  status("ann", undefined, { name: "after pairing again" }),
  logins("ann", {}, inOwn),
  disconnect("bob", of("home"), { name: "somebody else's" }),
  disconnect("ann", of("home"), { name: "the first" }),
  disconnect("ann", of("home"), { name: "the first again" }),
  status("ann", undefined, { name: "without the first" }),
  list("ann", {}, { name: "without the first" }),
  list("ann", {}, { ...inOwn, name: "of its own Space without the first" }),
  save("ann", { name: "mail", title: "Of nobody now" }),
  disconnect("ann", of("work"), { name: "the other" }),
  list("ann", {}, { name: "without any" }),
  {
    ...status("ann", undefined, { name: "at the end" }),
    before: async (world) => {
      const all = async (table) => {
        const { rows } = await world.owner.query(
          `SELECT * FROM "${table}" WHERE "userId" LIKE $1 AND "ciphertext" NOT IN ('v2:', 'v2:broken')`,
          [`${world.tag}%`],
        );
        return rows;
      };
      const holds = ({ id, ciphertext }) => {
        try {
          const { mark } = JSON.parse(opened(ciphertext, id));
          // Sorted by ids that are random.
          if (typeof mark === "string")
            return JSON.parse(mark)
              .map(([, synced]) => synced)
              .sort();
          return opened(ciphertext, id)
            .replace(/(?<=(key|keyId)":")[\w-]{43}/g, "<key>")
            .replace(/(?<=")c[\w-]{16}(?=\\?")/g, "<drawn>");
        } catch {
          return "unreadable";
        }
      };
      const vault = await all("vault_credentials");
      const secrets = (await all("secrets")).filter(({ kind }) => /^credential-prov/.test(kind));
      world.saved.holds = [
        ...vault.map((row) => [row.userId, row.spaceId, row.name, row.origin, holds(row)]),
        ...secrets.map((row) => [row.userId, row.spaceId, row.kind, holds(row)]),
      ].map((row) => JSON.stringify(row).replace(/(?<=:)c[\w-]{16}(?=")/g, "<drawn>"));
    },
  },
];

const masked = (table, where = "true", person = "userId") =>
  `SELECT regexp_replace(to_jsonb(one)::text, '(?<=[":])c[A-Za-z0-9_-]{16}"', '<drawn>"', 'g')::jsonb AS row
    FROM "${table}" AS one WHERE "${person}" LIKE $1 AND ${where}`;
export const queries = {
  secrets: masked("secrets"),
  vault_credentials: masked("vault_credentials", `"ciphertext" <> 'v2:'`),
  security_events: masked("security_events"),
  audit_events: masked("audit_events", "true", "actorId"),
};
/** What each connection was asked, and everything that is kept, opened. */
export const requests = (world) => [
  ...["dee-home", "fay-home", "gus-home", "ivy-slow", "eve-good"].map((name) => [
    name,
    asked(world.id(name)),
  ]),
  ...[world.saved.home, world.saved.work].map(asked),
  world.saved.holds.map((row) => world.plain(row)).sort(),
];
