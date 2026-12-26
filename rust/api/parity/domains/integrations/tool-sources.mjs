// Adding tools from an API, a tool server or a skill, searching for services and skills, and
// signing in to an app on another device. All of it is asked through the fake proxy.
import { createHmac } from "node:crypto";
import { allows, install, policy, restricted } from "../../integrations.mjs";
import * as tools from "../../tool-servers.mjs";
import { at, begin, requests as ofApis, shared } from "../../tool-sources.mjs";
import { AUTH_SECRET, DAY, NOW } from "../../world.mjs";
import { opened } from "../vault.mjs";

const { sealDeviceFlowSession } = await import(
  new URL("../../../../../apps/api/src/integrations/mcp-device-flow.ts", import.meta.url).href
);
const flowKey = createHmac("sha256", AUTH_SECRET).update("mcp-device-flow").digest("hex");
const KEY = "good-key";
const LONG_KEY = `BEGIN\n${"k".repeat(20)}\nEND`;

export async function seed(world) {
  await install(world, "allowed", { kind: "api" });
}

const add = (name, input, extra) => ({
  // A refused address is recorded beside the answer.
  ...{ call: "capabilities/install", as: "ann", name: `install ${name}`, goesOn: 250 },
  ...{ unorderedLog: true, ...extra },
  input: (world) => ({
    ...{ kind: "api", name: ` ${name} `, config: { openApi: true } },
    ...(typeof input === "function" ? input(world) : input),
  }),
});
/** An API with this address, and what else is entered. */
const api = (kind, more, extra) =>
  add(kind, (world) => ({ source: at(world, kind), ...more }), extra);
const graph = (kind, more, extra) =>
  add(kind, (world) => ({ kind: "graphql", source: at(world, kind), config: {}, ...more }), extra);
const mcp = (kind, more, extra) =>
  add(
    `server ${kind}`,
    (world) => ({ kind: "mcp", source: `${tools.at(world, kind)}/mcp`, config: {}, ...more }),
    extra,
  );
const bearer = { auth: { type: "bearer" } };
/** Both APIs name what is in an install alike, which only shows where both add the same. */
const digests = new Map();
const alike = (step) => ({
  ...step,
  save: (_, answer) => {
    const { digest } = answer;
    if (!digests.has(step.name)) digests.set(step.name, digest);
    if (!digest || digests.get(step.name) !== digest)
      throw new Error(`${step.name}: ${JSON.stringify(answer)}`);
  },
});
const operation = { id: "a", method: "GET", path: "/a" };
const PETS = "https://pets.apis.example";

const search = (query, extra) => ({
  ...{ call: "capabilities/catalogSearch", as: "ann", name: `search services ${query}` },
  input: { query, usePublicCatalog: true, ...extra },
});
const skills = (query) => ({
  ...{ call: "marketplace/skillDirectorySearch", as: "ann", input: { query } },
  name: `search skills ${query}`,
});
const begins = (word, extra) => ({
  ...{ call: "capabilities/deviceFlow/begin", as: "ann", name: `begin ${word}` },
  ...{ input: { presetId: " github " }, each: begin(word), drawn: /(?<="sessionToken":")[\w-]+/ },
  ...extra,
});
const session = (more, by) => (world) => {
  const actor = { userId: world.id(by?.[0] ?? "ann"), spaceId: world.id(by?.[1] ?? "home") };
  const payload = { presetId: "github", deviceCode: "waits", expiresAt: NOW + DAY, ...more };
  return { sessionToken: sealDeviceFlowSession(payload, actor, flowKey) };
};
const polls = (name, input, extra) => ({
  ...{ call: "capabilities/deviceFlow/poll", as: "ann", name: `poll ${name}`, input, ...extra },
});

export const steps = [
  ...[
    ["usual", "none", "no list", "marked", "null", "html", "silent", "moved", "same", "refused"],
    ["down", "large", "streamed", "cut", "late", "", "  "],
  ]
    .flat()
    .map((word) => search(word)),
  search(" A&b = \u00e9 ", {}),
  { ...search("usual", { usePublicCatalog: false }), name: "search no public catalog" },
  { ...search("usual", { usePublicCatalog: undefined }), name: "search the usual catalog" },
  { ...search("x".repeat(500)), name: "search too much" },
  { ...search("usual"), as: undefined, name: "search as nobody" },
  ...["usual", "none", "no list", "marked", "null", "html", "silent", "moved", "same", "refused"]
    .concat("down", "large", "streamed", "cut", "late", "a", " a ", "huge")
    .map((word) => skills(word)),

  add("a plugin of the organization's", { organization: true, source: PETS }),
  add("a plugin", { kind: "plugin", source: "nothing" }, { native: false }),
  alike(add("a skill", { kind: "skill", source: " s ", config: { b: [1.5, 1e21], a: "\u0000" } })),
  add("a skill with a credential", { kind: "skill", source: "s", credential: "x" }),
  add("a skill without one", { kind: "skill", source: "s", credential: "  ", config: undefined }),
  add("an unknown kind", { kind: "other", source: "s" }),
  add("a nameless one", { kind: "skill", name: "\u202e x\u0000 ", source: "a\u0000b" }),
  alike(add("the same API", { source: `${PETS}/?a=1` })),
  alike(
    add("operations", {
      source: `${PETS}/base`,
      config: { headers: { "X-More": "m" }, operations: [operation, { ...operation, id: "b" }] },
    }),
  ),
  ...[
    ...["pets", "yaml", "marked", "elsewhere", "inside", "keyed-server", "bare", "page", "empty"],
    ...["silent", "moved", "away", "inward", "circles", "lost", "down", "large", "streamed"],
    "cut",
  ].map((kind) => api(kind)),
  api("late", {}, { name: "install a slow API" }),
  api("lost", { credential: "c0vert-key", config: { openApi: true, ...bearer } }),
  api("keyed"),
  api("keyed", { credential: ` ${KEY} `, config: { openapi: true, ...bearer } }),
  api("keyed", { credential: "bad-key", config: { openApi: true, ...bearer } }),
  api("keyed", { credential: KEY, config: { openApi: true } }),
  api("keyed", { config: { openApi: true, ...bearer } }),
  api("keyed", {
    credential: KEY,
    config: { openApi: true, auth: { type: "header", name: "X-Key" }, headers: { "X-More": "a" } },
  }),
  api("keyed", {
    credential: KEY,
    config: { openApi: true, auth: { type: "query", name: "key" }, headers: { Accept: "a/b" } },
  }),
  api("keyed", { credential: "k\u20ac-secret", config: { openApi: true, ...bearer } }),
  api("pets", { config: { openApi: true, auth: { type: "odd" }, headers: { "b d": "x" } } }),
  api("pets", { config: { operations: [{ ...operation, method: "GET " }] } }),
  api("pets", { config: {} }),
  add("an API in the network", { source: "https://127.0.0.1/" }),
  add("an API without TLS", { source: "http://pets.apis.example/" }),
  add("no address", { source: "pets" }),
  add("a telling address", { source: `${PETS}/?token=a` }),
  add("a credential in the address", { source: `${PETS}/${KEY}`, credential: KEY }),
  add("one in a name", { source: PETS, credential: KEY, config: { [`a${KEY}`]: 1 } }),
  add("one in a value", { source: PETS, credential: KEY, config: { a: [{ b: `${KEY}b` }] } }),
  add("one that is a number", { source: PETS, credential: "12345678", config: { a: 123456789 } }),
  add("a part of one", { source: PETS, credential: LONG_KEY, config: { a: "k".repeat(21) } }),
  add("a short one", { kind: "mcp", source: `${PETS}/short`, credential: "short", config: {} }),
  add("too much", { kind: "skill", source: "s", config: { a: "\u00e9".repeat(1_999_993) } }),
  add("as much as fits", { kind: "skill", source: "s", config: { a: "\u00e9".repeat(1_999_992) } }),

  graph("graph"),
  graph("graph", { credential: KEY, config: { ...bearer, headers: { "X-More": "m" } } }),
  graph("graph-failed", { credential: "c0vert-key", config: bearer }),
  ...["graph-null", "page", "lost", "away", "large", "cut"].map((kind) => graph(kind)),
  add("a GraphQL API in the network", { kind: "graphql", source: "https://10.0.0.1/", config: {} }),

  mcp("open-again-added"),
  mcp("open", { config: { preset: "none known", headers: { "X-Key": "k" }, more: 1 } }),
  mcp("keyed", { credential: KEY, config: bearer }),
  mcp("keyed", { credential: "bad-key-value", config: bearer }),
  mcp("keyed", { credential: "good", config: { auth: { type: "header", name: "x-key" } } }),
  ...[
    "empty",
    "forbidden",
    "down",
    "missing",
    "page",
    "moved",
    "refusing",
    "listless",
    "usual",
  ].map((kind) => mcp(kind)),
  mcp("open", { config: { preset: "github" }, credential: KEY }),
  mcp("open", { config: { preset: "GitHub" }, credential: KEY }),
  mcp("open", { config: { preset: "github" } }),
  alike(mcp("open", { name: "Preset", config: { preset: "deepwiki", auth: { type: "odd" } } })),
  mcp("open", { config: { preset: "exa" } }),
  mcp("open", { config: { preset: "executor" }, credential: KEY }),
  add("a server in the network", { kind: "mcp", source: "http://localhost:1/", config: {} }),

  begins("usual", { save: (world, { sessionToken }) => (world.saved = { sessionToken }) }),
  polls("own", (world) => world.saved),
  polls("crossed", (world) => world.saved, { crossed: true }),
  polls("by another", (world) => world.saved, { as: "bob" }),
  begins("coded", { save: (world, { sessionToken }) => (world.saved = { sessionToken }) }),
  polls("crossed until it is there", (world) => world.saved, { crossed: true }),
  ...[
    ...["texts", "usually", "spaced", "form", "null", "codeless", "insecure", "relative"],
    ...["fraction", "zero", "refused", "cut"],
  ].map((word) => begins(word)),
  begins("usual", { input: { presetId: "linear" }, name: "begin another app" }),
  begins("usual", { input: { presetId: "GITHUB" }, name: "begin in capitals" }),
  begins("usual", { input: { presetId: " " }, name: "begin nothing" }),
  ...[
    ...["waits", "slow", "slower", "slowest", "ended", "denied", "odd", "number", "nothing"],
    ...["empty", "array", "html", "failing", "good-key", "bad-key-value"],
  ].map((deviceCode) => polls(deviceCode, session({ deviceCode }))),
  polls("too late", session({ expiresAt: NOW - 1 })),
  polls("no moment", session({ expiresAt: 0 })),
  polls("no code", session({ deviceCode: "" })),
  polls("an app that is gone", session({ presetId: "gone" })),
  polls("an app without it", session({ presetId: "linear" })),
  polls("one of bob's", session({}, ["bob"])),
  polls("one of another Space", session({}, ["ann", "away"])),
  ...["x", "AAAA", "a".repeat(80), "", "x".repeat(8193)].map((sessionToken, index) =>
    polls(`broken ${index}`, { sessionToken }),
  ),

  // What limits members.
  mcp("open", {}, { as: "bob", before: restricted(["capability", "allowed"]) }),
  api("pets", {}, { as: "bob" }),
  begins("usual", { as: "bob", name: "begin as a limited member" }),
  polls("as a limited member", session({}, ["bob"]), { as: "bob" }),
  add("a skill as a limited member", { kind: "skill", source: "s", config: {} }, { as: "bob" }),
  mcp("open", {}, { name: "install as the owner" }),
  polls("as the owner", session({ deviceCode: "good-key" })),
  { ...mcp("open", {}, { as: "bob", before: policy() }), name: "install as a member" },
  mcp("open", {}, { before: allows(false, true, true), name: "install a refused server" }),
  begins("usual", { name: "begin refused" }),
  polls("refused", session({})),
  api("pets", {}, { name: "install an API without servers" }),
  api("pets", {}, { before: allows(true, true, false), name: "install a refused API" }),
  graph("graph", {}, { name: "install a refused GraphQL API" }),
  mcp("open", {}, { name: "install a server without APIs" }),
  {
    ...{ call: "capabilities/list", as: "ann", before: allows(true, true, true), unordered: true },
    // Opens what was sealed, for `requests` to compare.
    after: () => {},
  },
  { call: "capabilities/list", as: "bob", unordered: true, before: open },
];

/** Reads the credentials of a world's installs. */
async function open(world) {
  const { rows } = await world.owner.query(
    `SELECT install."name", secret."id", secret."ciphertext", secret."kind", secret."spaceId"
      FROM "capability_installs" AS install JOIN "secrets" AS secret ON secret."id" = install."secretId"
      WHERE install."userId" LIKE $1 ORDER BY install."createdAt"`,
    [`${world.tag}%`],
  );
  world.held = rows.map(({ id, ciphertext, ...row }) => [row, opened(ciphertext, id)]);
}

export const tables = ["capability_installs", "secrets", "audit_events", "security_events"];
export const queries = {
  policies: `SELECT to_jsonb(policy) - 'updatedAt' AS row FROM "space_policies" AS policy WHERE "spaceId" LIKE $1`,
};
export const requests = (world) => [
  ofApis(world),
  tools.requests(world),
  world.held,
  half(world, shared(["integrations.sh", "catalog.example", "skills.sh", "github.com"])),
];
/** Each request to a shared host comes from one API and then from the other. */
function half(world, lines) {
  const steps = lines.length / 2;
  const isOdd = world.tag.startsWith("t") ? 0 : 1;
  return [steps, lines.filter((_, index) => index % 2 === isOdd)];
}
