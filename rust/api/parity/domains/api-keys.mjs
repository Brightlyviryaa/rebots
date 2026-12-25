import { ago } from "../world.mjs";

export async function seed(world) {
  await world.confirm("ann", "ann", ago(-1));
  await world.confirm("bob", "bob", ago(0.5));
  await world.session("borrowed", "bob", "org");
  await world.confirm("borrowed", "ann", ago(-1));
  await world.session("oidc", "ann", "org");
  await world.insert("verification", {
    id: world.id("oidc"),
    identifier: `oidc-reauth-${world.id("session-oidc")}`,
    value: world.id("ann"),
    expiresAt: ago(-1),
  });
  const key = (name, extra) =>
    world.insert("api_keys", {
      id: world.id(`key-${name}`),
      name,
      start: "rkz_",
      referenceId: world.id("ann"),
      key: world.id(name),
      createdAt: ago(3),
      updatedAt: ago(3),
      ...extra,
    });
  await key("first", { lastRequest: ago(1) });
  await key("second", { name: null, start: null, createdAt: ago(2) });
  await key("theirs", { referenceId: world.id("bob") });

  const client = async (name, person, redirectUris, extra = {}) => {
    await world.insert("oauthClient", {
      id: world.id(`client-${name}`),
      clientId: world.id(name),
      redirectUris,
      createdAt: ago(1),
      updatedAt: ago(1),
    });
    const of = { clientId: world.id(name), userId: world.id(person), scopes: ["mcp:use"] };
    const at = { createdAt: ago(1), updatedAt: ago(1) };
    await world.insert("oauthConsent", { id: world.id(`consent-${name}`), ...of, ...at, ...extra });
    return of;
  };
  const web = await client("web", "ann", ["https://App.example:8443/back", "https://b.example/"]);
  await world.insert("oauthConsent", {
    id: world.id("consent-again"),
    ...web,
    createdAt: ago(3),
    updatedAt: ago(3),
  });
  await client("editor", "ann", ["cursor://some.editor/back"], { updatedAt: ago(0.5) });
  await client("scheme", "ann", ["com.example.app:/back"], { updatedAt: ago(0.4) });
  await client("odd", "ann", ["not an address"], { updatedAt: ago(2) });
  await client("none", "ann", [], { updatedAt: ago(4) });
  await client("profile", "ann", ["https://c.example"], { scopes: ["profile"] });
  await client("theirs", "bob", ["http://localhost:80/"]);
}

const call = (path, as, input, extra = {}) => ({
  call: path,
  as,
  name: `${path} ${as} ${JSON.stringify(input)}`,
  input,
  ...extra,
});
const full = async (world) => {
  await world.owner.query(
    `INSERT INTO "api_keys" ("id", "referenceId", "key", "createdAt", "updatedAt")
      SELECT $1 || n, $1, n, now() - interval '9 days', now() - interval '9 days' FROM generate_series(1, 50) n`,
    [world.id("ann")],
  );
};
const emptied = (world) =>
  world.owner.query(`DELETE FROM "api_keys" WHERE "name" IS NULL AND "id" LIKE $1`, [
    `${world.id("ann")}%`,
  ]);
const held = (until) => (world) =>
  world.owner.query(
    `INSERT INTO "leases" ("key", "fence", "expiresAt")
      VALUES ($1, nextval('leases_fence_seq'), now() + $2::interval)
      ON CONFLICT ("key") DO UPDATE SET "expiresAt" = EXCLUDED."expiresAt"`,
    [`api-key-create:${world.id("ann")}`, until],
  );
const asked = (world) => ({ authorization: `Bearer ${world.saved.key}` });

export const steps = [
  call("apiKeys/settingsPage", "ann"),
  call("apiKeys/list", "ann"),
  call("apiKeys/list", "cat"),
  call("apiKeys/create", "bob", { name: "Too late" }),
  call("apiKeys/create", "ann", { name: "" }),
  call(
    "apiKeys/create",
    "ann",
    { name: " A \u202escript " },
    {
      save: (world, answer) => {
        world.saved.key = answer.key;
        world.saved.keyId = answer.id;
      },
    },
  ),
  // The TypeScript API, which still answers what a key opens, finds the one Rust made.
  {
    url: "/api/v1/models",
    method: "GET",
    name: "a new key opens the public API",
    headers: asked,
    native: false,
  },
  call("apiKeys/create", "oidc", { name: "After signing in again" }),
  call("apiKeys/create", "borrowed", { name: "Someone else's proof" }),
  call("apiKeys/create", "cat", { name: "No proof" }),
  call("apiKeys/create", "ann", { name: "Meanwhile" }, { before: held("1 minute") }),
  call("apiKeys/create", "ann", { name: "Lapsed" }, { before: held("-1 minute") }),
  call("apiKeys/create", "ann", { name: "One too many" }, { before: full }),
  call("apiKeys/list", "ann", undefined, { before: emptied }),
  call("apiKeys/revoke", "ann", (world) => ({ id: world.id("key-theirs") }), { name: "of bob" }),
  call("apiKeys/revoke", "ann", (world) => ({ id: world.saved.keyId }), { name: "of ann" }),
  call("apiKeys/revoke", "ann", (world) => ({ id: world.saved.keyId }), { name: "again" }),

  call("mcpClients/list", "ann"),
  call("mcpClients/list", "bob"),
  call("mcpClients/disconnect", "bob", (world) => ({ id: world.id("web") }), { name: "not his" }),
  call("mcpClients/disconnect", "ann", (world) => ({ id: world.id("web") }), {
    name: "disconnect",
  }),
  call("mcpClients/disconnect", "ann", (world) => ({ id: world.id("web") }), { name: "once more" }),
  call("mcpClients/list", "ann"),
];

export const tables = ["oauthConsent", "audit_events"];
export const queries = {
  api_keys: `SELECT to_jsonb(k) - 'key' || jsonb_build_object('hash', length(k."key")) AS row
    FROM "api_keys" k WHERE "referenceId" LIKE $1`,
  leases: `SELECT to_jsonb(l) AS row FROM "leases" l WHERE "key" LIKE 'api-key-create:' || $1`,
};
