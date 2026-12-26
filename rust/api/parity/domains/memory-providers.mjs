// Connecting a service that bots remember in, for an account and for a Space. The services are the
// fake proxy's.
import { askedOf, key, own } from "../memory-services.mjs";
import { ago } from "../world.mjs";
import { opened, stored } from "./vault.mjs";

const ACCOUNT = "memory-provider-account";
const json = (value) => (typeof value === "string" ? value : JSON.stringify(value));

/** Puts a sealed row of an account in the place of any other. */
export async function account(world, person, value, { days = 2, name = "one", sealedFor } = {}) {
  const id = world.id(`secret-${person}-${name}`);
  await world.insert("secrets", {
    ...{ id, userId: world.id(person), spaceId: null, kind: ACCOUNT, createdAt: ago(days) },
    ciphertext: stored(json(value), sealedFor ?? id),
  });
}
/** A connection of a Space. */
export async function connected(world, space, person, credentials, extra = {}, more = {}) {
  const id = world.id(`secret-${space}`);
  const of = { userId: world.id(person), spaceId: world.id(space) };
  await world.insert("secrets", {
    ...{ id, ...of, kind: "memory-provider", createdAt: ago(3) },
    ciphertext: stored(json(credentials), more.sealedFor ?? id),
  });
  const { settings = {}, ...columns } = extra;
  await world.insert("space_memory_configs", {
    ...{ id: world.id(`config-${space}`), ...of, provider: "supermemory", secretId: id },
    ...{ settings: json(settings), createdAt: ago(3), updatedAt: ago(1), ...columns },
  });
}

const PEOPLE = ["dee", "eve", "fay", "gus", "hal", "ivy", "jan", "kim", "lee", "max", "ned", "odd"];
const cloud = { mode: "cloud", baseUrl: "https://api.supermemory.ai" };

export async function seed(world) {
  for (const person of PEOPLE) {
    await world.person(person);
    await world.organization(`org-${person}`, { [person]: "owner" });
    await world.space(`space-${person}`, `org-${person}`, [person], { isDefault: true });
    await world.session(person, person, `org-${person}`);
  }
  // Only an owner may change what a whole Space remembers in.
  await world.owner.query(
    `UPDATE "space_members" SET "role" = 'owner' WHERE "userId" = ANY($1) AND "spaceId" <> $2`,
    [[...PEOPLE, "ann"].map((person) => world.id(person)), world.id("away")],
  );
  const holds = (provider, settings, act, scope = "shared") => ({
    ...{ provider, settings, credentials: { apiKey: key(world, act) } },
    defaultMemoryScope: scope,
  });
  // Rows of accounts, good and bad.
  await account(world, "eve", holds("supermemory", cloud, "old"), { days: 5, name: "two" });
  await account(world, "eve", holds("honcho", { reasoningLevel: "high" }, "works"));
  await account(world, "fay", { provider: "honcho" });
  await account(world, "gus", holds("honcho", {}, "works"), { sealedFor: "another" });
  await account(world, "hal", holds("mem", { a: "b" }, "works"));
  await account(world, "ivy", holds("honcho", {}, "works", "strange"));
  await account(world, "jan", "nothing");
  // Connections of Spaces, good and bad.
  const space = (person, ...rest) => connected(world, `space-${person}`, person, ...rest);
  await space("kim", ` ${key(world, "works")} `, { settings: { ...cloud, a: 4, b: null } });
  await space(
    "lee",
    { apiKey: key(world, "works"), other: 4 },
    { provider: "honcho", settings: { workspaceId: "w", reasoningLevel: "max" } },
  );
  await space("max", "nothing", { provider: "honcho" });
  await space(
    "ned",
    { apiKey: key(world, "works") },
    { provider: "mem", settings: { a: "b" }, defaultMemoryScope: "shared" },
  );
  await space("odd", { apiKey: "" }, { settings: [1, 2], updatedAt: ago(-3) });
}

const at = (path, as, input, { name = "", ...extra } = {}) => ({
  call: `memory/${path}`,
  ...{ as, input, unorderedLog: true },
  name: `${path} ${as} ${name || JSON.stringify(typeof input === "function" ? "" : (input ?? "")).slice(0, 110)}`,
  ...extra,
});
const call = (path) => (as, input, extra) => at(path, as, input, extra);
export const [read, connect, update, scope, disconnect] = [
  ...["providerConfig", "connectProvider", "updateProvider", "setDefaultScope"],
  "disconnectProvider",
].map(call);
const ACCOUNTS = { scope: "account" };
const SPACES = { scope: "space" };
/** What each says in its own words of an answer that is no MCP, or that was cut off. */
const UNREADABLE =
  /(?<=Serenity is unreachable: )(\[\\n.*|Invalid answer at .*|terminated.*)(?="}})/;
/** Connects a service of the cloud with a key that has it do something. */
export const tries = (as, provider, settings, act, more = {}, extra = {}) =>
  connect(
    as,
    (world) => ({
      ...{ provider, settings: typeof settings === "function" ? settings(world) : settings },
      credentials: { [provider === "serenity" ? "token" : "apiKey"]: key(world, act) },
      ...more,
    }),
    {
      name: `${provider} ${typeof settings === "function" ? "of one's own" : json(settings)} ${act} ${json(more)}`,
      ...(provider === "serenity" && { drawn: UNREADABLE }),
      // That an address was refused is noted beside the answer.
      ...((settings.baseUrl || settings.endpoint) && { goesOn: 250 }),
      ...extra,
    },
  );
const kept = { save: (world, answer) => (world.saved.version = answer.connectionVersion) };
const same = (more) => (world) => ({
  ...{ expectedConnection: world.saved.version },
  ...(typeof more === "function" ? more(world) : more),
});
const WRONG = "0".repeat(64);
const self = (service, more) => (world) => ({
  ...{ mode: "local", baseUrl: own(world, service), ...more },
});
const honcho = { settings: {}, credentials: {} };

const STATUSES = ["200", "204", "300", "304", "400", "401", "403", "404", "429", "500", "503"];
const FAULTS = ["moved", "html", "blank", "gone", "huge", "chunks", "cut", "list", "null"];
const EVERY = [...STATUSES, ...FAULTS, "cut off while down"];
const SERVICES = ["supermemory", "honcho", "hindsight", "mnemoverse"];
const brains = [
  ...["works", "reads", "writes", "empty", "apps", "pages", "session", "stays", "slowly"],
  ...["listless", "odd", "refusing", "ancient", "unheard", "limited", "seconds", "dated"],
  ...["limited later", "echoes", "streams"],
];
const place = (baseUrl, provider = "honcho") => [
  provider,
  { mode: "local", baseUrl },
  "works",
  ACCOUNTS,
];
const PLACES = [
  ...["", " ", "nothing", "ftp://a.example", "http://public.example", "https://me@a.example"],
  ...[
    "https://me:pw@a.example",
    "https://a.example/?",
    "https://a.example/#",
    "https://a.example?b",
  ],
  ...[
    "http://127.0.0.1:3954/near",
    "http://localhost:3954",
    "https://localhost",
    "http://[::1]:3954",
  ],
  ...["https://10.0.0.5", "http://192.168.1.4:8000/", "https://100.64.0.1", "https://[fd00::1]"],
  ...[
    "https://169.254.169.254",
    "https://169.254.1.1/x",
    "https://[fe80::1]",
    "http://100.100.100.200",
  ],
  ...["https://metadata.google.internal", "https://metadata", "https://printer.local"],
  ...[
    "https://nas.home.arpa",
    "https://box",
    "http://box:8000",
    "https://a.internal/",
    "https://0.0.0.0",
  ],
  ...["https://192.0.2.2", "https://93.184.216.34:9", "HTTPS://api.honcho.dev:443/x"],
  ...["http://api.honcho.dev", "https://a.example:99999", "https://exa mple.com", "//a.example"],
];

export const steps = [
  at("providers", "ann"),
  at("providers", "bob"),
  at("providers", undefined),
  read("ann"),
  read("ann", ACCOUNTS),
  read("ann", SPACES),
  read("bob", { scope: "team" }),
  read(undefined),

  // Every row there may be.
  ...PEOPLE.flatMap((person) => [
    read(person),
    read(person, ACCOUNTS),
    read(person, SPACES),
    update(person, honcho, { name: "as it is" }),
    update(person, { ...honcho, scope: "account" }, { name: "the account's as it is" }),
    update(person, (world) => ({ settings: {}, credentials: { apiKey: key(world, "new") } }), {
      name: "with another key",
    }),
    read(person, undefined, { name: "after its changes" }),
  ]),

  update("kim", { settings: { mode: "cloud" } }, { name: "with a key that has no name" }),

  // Connecting to clouds, and what they may answer.
  ...SERVICES.flatMap((service) => [
    tries("ann", service, {}, "works", ACCOUNTS),
    tries("ann", service, { mode: "cloud" }, "works", {
      ...ACCOUNTS,
      defaultMemoryScope: "shared",
    }),
    read("ann", undefined, { name: `after ${service}` }),
    ...EVERY.map((act) => tries("bob", service, { mode: "cloud" }, act, ACCOUNTS)),
  ]),
  ...STATUSES.map((status) =>
    tries("bob", "supermemory", { mode: "cloud" }, `d${status}`, ACCOUNTS),
  ),
  ...EVERY.map((act) =>
    tries("bob", "hindsight", { recallBanks: `fine-works, bad-${act}` }, "works", ACCOUNTS),
  ),
  tries("bob", "honcho", {}, "late", ACCOUNTS),
  tries("bob", "mnemoverse", {}, "late", ACCOUNTS),
  tries("bob", "hindsight", { recallBanks: "a-late,b-late" }, "works", ACCOUNTS),

  // And to servers that members run.
  ...["supermemory", "honcho", "hindsight", "caura"].flatMap((service) => [
    tries("ann", service, self(service), "works", ACCOUNTS),
    read("ann", ACCOUNTS, { name: `after a ${service} of one's own` }),
    ...EVERY.map((act) => tries("bob", service, self(service), act, ACCOUNTS)),
  ]),
  ...["finds", "nameless", "scored", "empty", "other", "late"].map((act) =>
    tries("bob", "caura", self("caura"), act, ACCOUNTS),
  ),
  ...brains.map((act) =>
    tries("bob", "serenity", (world) => ({ endpoint: own(world, "serenity") }), act, ACCOUNTS),
  ),
  ...["works", "reads", "pages", "apps"].map((act) =>
    tries(
      "bob",
      "serenity",
      (world) => ({
        endpoint: `${own(world, "serenity")}/x/mcp/`,
        allowWrites: "true",
        brainLabel: " B ",
      }),
      act,
      ACCOUNTS,
      { name: `serenity ${act} that writes` },
    ),
  ),
  ...EVERY.filter((act) => act !== "list").map((act) =>
    tries("bob", "serenity", (world) => ({ endpoint: own(world, "serenity") }), act, ACCOUNTS),
  ),
  tries("bob", "serenity", (world) => ({ endpoint: own(world, "serenity") }), "never", ACCOUNTS),
  read("bob", ACCOUNTS, { name: "after a brain" }),

  // Settings and places that no service takes.
  ...PLACES.map((address) => tries("bob", ...place(address))),
  ...PLACES.map((address) => tries("bob", ...place(address, "caura"))),
  ...PLACES.map((endpoint) => tries("bob", "serenity", { endpoint }, "works", ACCOUNTS)),
  ...["https://api.supermemory.ai/x", "http://127.0.0.1:3954", "https://a.internal"].map(
    (address) => tries("bob", ...place(address, "supermemory")),
  ),
  ...["https://api.hindsight.vectorize.io", "http://127.0.0.1:3954"].map((address) =>
    tries("bob", ...place(address, "hindsight")),
  ),
  ...[
    ["mem", {}],
    ["__proto__", {}],
    ["honcho", { mode: "other" }],
    ["honcho", { baseUrl: "https://a.example" }],
    ["honcho", { reasoningLevel: "most" }],
    ["honcho", { reasoningLevel: " " }],
    ["honcho", { workspaceId: "a b" }],
    ["honcho", { workspaceId: " w ", userPeerId: "me" }],
    ["honcho", { workspaceId: "w".repeat(513) }],
    ["honcho", { userPeerId: "me" }],
    ["honcho", { workspaceId: "w", userPeerId: "bot-1" }],
    ["honcho", { workspaceId: "w", userPeerId: "rakazo-shared" }],
    ["honcho", { indexNotes: "true", other: "x" }],
    ["honcho", { indexNotes: "yes" }],
    ["hindsight", { recallBudget: "most" }],
    ["hindsight", { recallFacts: "1" }],
    ["hindsight", { recallBanks: "a b" }],
    ["hindsight", { recallBanks: "a,..,b" }],
    ["hindsight", { recallBanks: "RAKAZO-x" }],
    ["hindsight", { recallBanks: Array.from({ length: 11 }, (_, number) => `b${number}`).join() }],
    [
      "hindsight",
      { recallBanks: " b , a,,b\nc", autoRecall: "false", retainConversations: "false" },
    ],
    ["hindsight", { recallBudget: "high", recallFacts: "true", skipUnrelated: "true" }],
    ["mnemoverse", { mode: "local", baseUrl: "x" }],
    ["supermemory", { mode: "x" }],
    ["supermemory", { mode: "local" }],
    ["caura", {}],
    ["caura", { baseUrl: "https://a.example", indexNotes: "true" }],
    ["serenity", {}],
    ["serenity", { endpoint: "x".repeat(3_000) }],
    ["serenity", { endpoint: "https://a.example", allowWrites: "maybe" }],
  ].map(([provider, settings]) => tries("bob", provider, settings, "works", ACCOUNTS)),
  ...["supermemory", "honcho", "hindsight", "mnemoverse", "caura", "serenity"].flatMap((provider) =>
    [
      "",
      " ",
      "short",
      "a b c d e f g",
      "kéy-kéy-kéy",
      "x\ny\nz\nabc",
      "x".repeat(4_097),
      "  padded-works  ",
    ]
      .map((given) => ({ [provider === "serenity" ? "token" : "apiKey"]: given }))
      .concat({}, { other: "12345678" })
      .map((credentials) =>
        connect(
          "bob",
          (world) => ({
            ...{ provider, credentials, ...ACCOUNTS },
            settings: {
              ...(provider === "caura" && { baseUrl: own(world, "caura") }),
              ...(provider === "serenity" && { endpoint: own(world, "serenity") }),
              ...(!["caura", "serenity"].includes(provider) && { mode: "cloud" }),
            },
          }),
          { name: `${provider} with ${JSON.stringify(credentials).slice(0, 40)}` },
        ),
      ),
  ),
  connect("bob", { provider: "", settings: {}, credentials: {} }),
  connect("bob", { provider: "honcho", settings: { a: 1 }, credentials: {} }),
  connect("bob", { provider: "honcho", settings: {}, credentials: {}, expectedEmpty: false }),
  connect("bob", { provider: "honcho", settings: {}, credentials: {}, defaultMemoryScope: "a" }),

  // An account's own.
  disconnect("ann", ACCOUNTS),
  disconnect("ann", undefined, { name: "again" }),
  disconnect("ann", { expectedConnection: WRONG }),
  scope("ann", { defaultMemoryScope: "shared" }, { name: "of nothing" }),
  scope("ann", { defaultMemoryScope: "shared", expectedConnection: WRONG }),
  update("ann", honcho, { name: "nothing" }),
  update("ann", { ...honcho, expectedConnection: WRONG }, { name: "another" }),
  tries("ann", "honcho", { workspaceId: "w" }, "works", { expectedEmpty: true }, kept),
  tries("ann", "honcho", {}, "works", { expectedEmpty: true }),
  scope("ann", { defaultMemoryScope: "shared", expectedConnection: WRONG }, { name: "of another" }),
  scope("ann", same({ defaultMemoryScope: "shared" }), { name: "of the same", ...kept }),
  update("ann", same({ settings: { workspaceId: "w", indexNotes: "true" } }), {
    ...{ name: "but its credentials", ...kept },
  }),
  update("ann", same({ settings: { workspaceId: "w" }, credentials: { apiKey: "" } }), {
    ...{ name: "with an empty key", ...kept },
  }),
  update("ann", same({ settings: { workspaceId: "other" } }), { name: "to another workspace" }),
  update(
    "ann",
    same((world) => ({
      ...{ settings: { workspaceId: "other" }, credentials: { apiKey: key(world, "works") } },
    })),
    { name: "to another workspace with a key", ...kept },
  ),
  update("ann", same({ settings: { mode: "local", baseUrl: "https://a.example" } }), {
    name: "to a server without a key",
  }),
  update("ann", same({ settings: { workspaceId: "a b" } }), { name: "wrongly" }),
  tries("ann", "honcho", self("honcho", { workspaceId: "w" }), "works", {}, kept),
  update(
    "ann",
    same((world) => ({
      ...{ settings: { mode: "local", workspaceId: "w", baseUrl: `${own(world, "honcho")}//` } },
    })),
    { name: "with more slashes", ...kept },
  ),
  update("ann", same({ settings: { mode: "local", workspaceId: "w" } }), { name: "without where" }),
  disconnect("ann", { expectedConnection: WRONG }, { name: "another" }),
  disconnect("ann", same({}), { name: "the same" }),
  read("ann", undefined, { name: "without any" }),
  // Rows that cannot be read are replaced, and removed.
  ...["fay", "gus", "ivy", "jan"].flatMap((person) => [
    disconnect(person, { ...ACCOUNTS, expectedConnection: WRONG }),
    scope(person, { ...ACCOUNTS, defaultMemoryScope: "shared" }),
    tries(person, "honcho", {}, "works", { ...ACCOUNTS, expectedEmpty: true }),
    read(person, ACCOUNTS, { name: "after replacing it" }),
  ]),
  disconnect("hal", ACCOUNTS),
  disconnect("eve", ACCOUNTS),

  // A Space's own.
  ...["bob", "cat"].map((as) => tries(as, "honcho", {}, "works", SPACES)),
  tries("ann", "honcho", {}, "works", SPACES, {
    ...{ headers: (world) => ({ "x-rakazo-space-id": world.id("away") }), name: "as a guest" },
  }),
  tries("ann", "honcho", {}, "401", SPACES),
  tries("ann", "honcho", {}, "works", { ...SPACES, expectedEmpty: true }, kept),
  tries("ann", "honcho", {}, "works", { ...SPACES, expectedEmpty: true }, { name: "once more" }),
  read("bob"),
  read("bob", ACCOUNTS, { name: "beside the Space's" }),
  read("ann", ACCOUNTS, { name: "beside the Space's" }),
  update("bob", honcho, { name: "of the Space" }),
  scope("bob", { defaultMemoryScope: "shared" }, { name: "of the Space" }),
  disconnect("bob", undefined, { name: "of the Space" }),
  tries("bob", "honcho", {}, "works", {}, { name: "in place of the Space's" }),
  scope("ann", { defaultMemoryScope: "shared", expectedConnection: WRONG }, { name: "of a Space" }),
  scope("ann", same({ defaultMemoryScope: "shared" }), { name: "of the Space's", ...kept }),
  update("ann", same({ settings: {} }), { name: "the Space's as it is", ...kept }),
  update("ann", same({ settings: { workspaceId: "w", userPeerId: "me" } }), {
    name: "the Space's to a workspace",
  }),
  update(
    "ann",
    same((world) => ({
      ...{ settings: { workspaceId: "w", userPeerId: "me", indexNotes: "true" } },
      credentials: { apiKey: key(world, "works") },
    })),
    { name: "the Space's to a workspace with a key", ...kept },
  ),
  update("ann", { ...honcho, expectedConnection: WRONG }, { name: "another of the Space" }),
  tries("ann", "supermemory", self("supermemory"), "works", { defaultMemoryScope: "shared" }, kept),
  update("ann", same({ settings: { mode: "local", baseUrl: "https://a.example" } }), {
    name: "the Space's elsewhere",
  }),
  tries("ann", "hindsight", { recallBanks: "b\u202Ea,\u0000" }, "works"),
  tries(
    "ann",
    "serenity",
    (world) => ({ endpoint: own(world, "serenity"), brainLabel: "a\u0000\u202Eb" }),
    "works",
  ),
  read("ann", undefined, { name: "with odd letters" }),
  disconnect("ann", { expectedConnection: WRONG }, { name: "another of the Space" }),
  disconnect("ann", undefined, { name: "the Space's" }),
  disconnect("ann", SPACES, { name: "the Space's again" }),
  scope("ann", { ...SPACES, defaultMemoryScope: "shared" }, { name: "of no Space's" }),
  scope("ann", { ...SPACES, defaultMemoryScope: "shared", expectedConnection: WRONG }),
  update("ann", { ...honcho, ...SPACES }, { name: "no Space's" }),
  disconnect("ann", { ...SPACES, expectedConnection: WRONG }),
  ...["kim", "lee", "max", "ned", "odd"].flatMap((person) => [
    scope(person, { defaultMemoryScope: "shared" }),
    read(person, undefined, { name: "at the end" }),
  ]),
  { ...read("dee", undefined, { name: "at the end" }), before: open },
];

/** Reads everything that is kept, for `requests` to compare. */
export async function open(world) {
  const { rows } = await world.owner.query(
    `SELECT * FROM "secrets" WHERE "userId" LIKE $1 AND "kind" LIKE 'memory-provider%'`,
    [`${world.tag}%`],
  );
  const holds = ({ id, ciphertext }) => {
    try {
      return opened(ciphertext, id);
    } catch {
      return "unreadable";
    }
  };
  const held = rows.map((row) => [row.userId, row.spaceId, row.kind, holds(row)]);
  world.held = held.map((row) => world.plain(JSON.stringify(row))).sort();
}

const of = (table) => `SELECT to_jsonb(one) AS row FROM "${table}" AS one WHERE "userId" LIKE $1`;
export const queries = {
  secrets: of("secrets"),
  space_memory_configs: of("space_memory_configs"),
  security_events: of("security_events"),
  audit_events: `SELECT to_jsonb(one) AS row FROM "audit_events" AS one WHERE "actorId" LIKE $1`,
};
export const requests = (world) => [askedOf(world), world.held];
