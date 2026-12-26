// The clients administrators register for everyone who signs in to a tool server.
import { clientsRow, defaultClients } from "../../integrations.mjs";
import { opened } from "../vault.mjs";

const json = (value) => JSON.stringify(value);
const ISSUER = "https://issuer.example/";
const OTHER = "https://other.example/tenant";
const saved = (clients) => defaultClients(clientsRow(json(clients)));
const one = { client_id: "c", servers: ["https://a.example"] };
const full = {
  ...{ client_id: "full", client_secret: "eight or more", scope: "read write" },
  ...{ authorization_params: "access_type=offline", servers: ["https://a.example"] },
};
const NONE = defaultClients();
const FULL = saved({ [ISSUER]: full });
const BOTH = saved({ [ISSUER]: full, [OTHER]: one });

export async function seed(world) {
  await world.person("chief");
  await world.insert("member", {
    ...{ id: world.id("org-chief"), organizationId: world.id("org"), userId: world.id("chief") },
    ...{ role: "member", createdAt: new Date() },
  });
  await world.session("chief", "chief", "org");
  world.left = [];
}

const call = (name, input, { as = "chief", state = NONE, label = "" } = {}) => ({
  call: `mcp/defaultClients/${name}`,
  name: [name, as, json(input), label].join(" "),
  as,
  ...(input && { input }),
  each: state,
  async leaves(world) {
    const { rows } = await world.owner.query(
      `SELECT "ciphertext" FROM "integration_provider_configs" WHERE "id" = $1`,
      ["mcp-oauth-default-clients"],
    );
    const id = "integration-provider:mcp-oauth-default-clients";
    const readable = rows[0]?.ciphertext.startsWith("v2:");
    world.left.push(readable ? opened(rows[0].ciphertext, id) : (rows[0]?.ciphertext ?? null));
  },
});
const get = (extra) => call("get", undefined, extra);
const save = (input, extra) =>
  call(
    "save",
    { issuer: "https://issuer.example", clientId: "new", servers: ["https://a.example"], ...input },
    extra,
  );
const remove = (issuer, extra) => call("remove", { issuer }, extra);
const broken = (text, label) => get({ state: defaultClients(clientsRow(text)), label });

export const steps = [
  ...["ann", "bob"].flatMap((as) => [get({ as }), save({}, { as }), remove(ISSUER, { as })]),
  get(),
  get({ state: FULL }),
  get({ state: BOTH, label: "two" }),
  get({ state: defaultClients("nothing"), label: "unreadable" }),
  broken("[]", "a list"),
  broken("{", "no JSON"),
  broken(" ", "blank"),
  broken(json({ [ISSUER]: { ...one, more: 1 } }), "an unknown field"),
  broken(json({ [ISSUER]: { ...one, client_secret: "short" } }), "a short secret"),
  broken(json({ [ISSUER]: { ...one, servers: [] } }), "no servers"),
  broken(json({ [ISSUER]: { ...one, servers: ["https://a.example/mcp"] } }), "a server's address"),
  broken(json({ [ISSUER]: { ...one, servers: ["https://*.example"] } }), "a wildcard"),
  broken(json({ [ISSUER]: { ...one, servers: ["http://a.example"] } }), "no TLS"),
  broken(json({ [ISSUER]: { ...one, client_id: " " } }), "a blank client"),
  broken(json({ [ISSUER]: { ...one, authorization_params: "?state=x" } }), "the flow's own"),
  broken(json({ "http://issuer.example": one }), "an issuer without TLS"),
  broken(json({ "https://issuer.example?": one }), "an issuer with a mark"),
  broken(json({ [ISSUER]: one, "https://ISSUER.example": one }), "one twice"),
  broken(
    json({ [ISSUER]: { ...one, servers: ["https://a.example", "https://A.example:443/"] } }),
    "a server twice",
  ),

  save({}),
  save({ clientSecret: "a new secret", scope: " all ", authorizationParams: "?a=b&c=d" }),
  save({ clientSecret: "short" }),
  save({ clientSecret: "" }),
  save({ scope: " " }),
  save({ clientId: " " }),
  save({ authorizationParams: "client_id=x" }),
  save({ authorizationParams: "" }),
  save({ issuer: "https://issuer.example?a=b" }),
  save({ issuer: "http://issuer.example" }),
  save({ issuer: "ftp://issuer.example" }),
  save({ issuer: "https://ISSUER.example:443/a/../b" }),
  save({ servers: ["https://a.example/mcp?x=y", "https://A.example", "https://b.example:8443/"] }),
  save({ servers: ["http://a.example"] }),
  save({ servers: ["https://*.example"] }),
  save({ servers: [] }),
  save({ servers: Array.from({ length: 101 }, (_, at) => `https://a${at}.example`) }),
  save({}, { state: FULL, label: "another client" }),
  save({ clientId: "full" }, { state: FULL, label: "the same client" }),
  save({ clientId: "full", clientSecret: "another secret" }, { state: FULL, label: "a secret" }),
  save({ issuer: OTHER }, { state: FULL, label: "one more" }),
  save({ clientId: "full" }, { state: BOTH, label: "the first of two" }),
  save({}, { state: defaultClients("nothing"), label: "over unreadable ones" }),
  remove(ISSUER),
  remove(ISSUER, { state: FULL }),
  remove("https://issuer.example", { state: BOTH }),
  remove("https://missing.example", { state: FULL }),
  remove("not an address", { state: FULL }),
  remove(ISSUER, { state: defaultClients("nothing"), label: "unreadable ones" }),
  remove("", { state: FULL }),
  get({ label: "at the end" }),
];
export const tables = ["security_events"];
export const requests = (world) => world.left;
