// Connecting apps through Composio, Pipedream and DigitalOcean, for members and for the
// organization. The providers are the fake proxy's.
import {
  account,
  becomes,
  during,
  enter,
  forget,
  requests,
  SETTINGS as settings,
} from "../../app-providers.mjs";
import { configured, ofOrganization, policy, restricted, within } from "../../integrations.mjs";
import { ago, DAY, NOW } from "../../world.mjs";

export { requests, settings };

const row = (world, name, { app = "gmail", by = "composio", ref, ...extra } = {}) => {
  world.place = (world.place ?? 0) + 1;
  return world.insert("connections", {
    ...{ id: world.id(name), connectorId: by, provider: app, displayName: name },
    ...{ spaceId: world.id("home"), userId: world.id("ann"), status: "connected" },
    ...(ref !== undefined && { providerRef: ref }),
    createdAt: new Date(NOW - DAY + world.place),
    updatedAt: ago(1),
    ...extra,
  });
};

export async function seed(world) {
  await world.space("second", "org", ["ann", "bob"]);
  for (const [name, role] of [
    ["dan", "admin"],
    ["eve", "member"],
  ]) {
    await world.person(name);
    await world.insert("member", {
      ...{ id: world.id(`org-${name}`), organizationId: world.id("org"), userId: world.id(name) },
      ...{ role, createdAt: ago(2) },
    });
    await world.session(name, name, "org");
  }
  await world.owner.query(
    `UPDATE "space_members" SET "role" = 'owner' WHERE "userId" = $1 AND "organizationId" = $2`,
    [world.id("ann"), world.id("org")],
  );
  const everyone = ["ann", "bob", "dan", "eve"];
  enter(world, ...everyone, ...everyone.map((one) => `${one} in second`), "org:org");
}

const call = (name, as, input, { name: title, ...extra } = {}) => ({
  call: `connections/${name}`,
  name: [name, as, title ?? (typeof input === "function" ? "" : JSON.stringify(input))].join(" "),
  as,
  ...(input && { input }),
  ...extra,
});
const list = (as, name, extra) => call("list", as, undefined, { name, unordered: true, ...extra });
const catalog = (as, input, extra) => call("catalog", as, input, { unorderedLog: true, ...extra });
const tools = (as, connectorId, provider, extra) =>
  call("tools", as, { connectorId, provider }, extra);
/** Begins a sign-in and remembers its connection as `key`. */
const start =
  (procedure) =>
  (as, provider, key, { by, displayName = key, ...extra } = {}) =>
    call(
      procedure,
      as,
      { ...(by && { connectorId: by }), provider, displayName },
      {
        name: [by, provider, key].filter(Boolean).join(" "),
        save: (world, answer) => {
          world.saved[key] = answer.connectionId ?? "never-begun";
        },
        goesOn: 100,
        ...extra,
      },
    );
const begin = start("begin");
const share = start("beginForOrganization");
/** Asks about a connection that a step began, or else one that was there. */
const about =
  (procedure) =>
  (as, key, { name, ...extra } = {}) =>
    call(procedure, as, (world) => ({ connectionId: world.saved[key] ?? world.id(key) }), {
      name: name ? `${key} ${name}` : key,
      goesOn: 100,
      ...extra,
    });
const complete = about("complete");
const revoke = about("revoke");
const reconnect = about("reconnectOrganization");

const finished = (by, who, app, status = "ACTIVE", mailbox) => ({
  before: (world) => becomes(world, by, who, app, status, mailbox),
});
const set = (world, key, columns) => {
  const names = Object.keys(columns);
  const values = names.map((name) => {
    const value = columns[name];
    return value && typeof value === "object" && !(value instanceof Date)
      ? JSON.stringify(value)
      : value;
  });
  const assigned = names.map((name, index) => `"${name}" = $${index + 2}`).join(", ");
  return world.owner.query(`UPDATE "connections" SET ${assigned} WHERE "id" = $1`, [
    world.saved[key] ?? world.id(key),
    ...values,
  ]);
};
/** Leaves nothing connected, neither here nor at the providers. */
const clear = async (world) => {
  await world.owner.query(
    `DELETE FROM "connections" WHERE "spaceId" LIKE $1 OR "organizationId" LIKE $1`,
    [`${world.tag}%`],
  );
  for (const who of ["ann", "bob", "eve", "org:org"])
    for (const by of ["composio", "pipedream", "digitalocean"]) forget(world, by, who);
};
/** Begins anew with these connections and accounts. */
const anew = (...parts) => ({
  before: async (world) => {
    await clear(world);
    for (const part of parts) await part(world);
  },
});
const has = (name, extra) => (world) => {
  const { org, ref, ...columns } = extra ?? {};
  return row(world, name, {
    ...columns,
    ...(org && ofOrganization(world)),
    ...(ref !== undefined && { ref: typeof ref === "function" ? ref(world) : ref }),
  });
};
const own = (name) => (world) => world.id(name);
const at = (by, who, app, extra) => (world) => account(world, by, who, app, extra);
const refuses = (world, start) => during(world, start, () => [400, { error: { message: "No" } }]);
const PENDING = { status: "pending" };
const ERROR = { status: "error" };

const lists = [
  ...[{}, { query: "MAIL" }, { query: "  " }, { query: "zzz" }].map((it) => catalog("ann", it)),
  ...["composio", "pipedream", "digitalocean", "gone", "mcp", ""].map((connectorId) =>
    catalog("bob", { connectorId }),
  ),
  catalog("ann", { connectorId: "composio", query: " clo" }),
  list("ann", "nothing"),
];

const composio = [
  begin("ann", "gmail", "first"),
  complete("ann", "first", { name: "too early" }),
  list("ann", "one pending"),
  complete("ann", "first", {
    name: "done",
    ...finished("composio", "ann", "gmail", "ACTIVE", "A@x.example"),
  }),
  complete("ann", "first", { name: "again" }),
  complete("bob", "first", { name: "of ann" }),
  complete("ann", "missing"),
  complete("ann", "", { name: "nothing" }),
  tools("ann", "composio", "gmail"),
  tools("ann", "composio", "GMAIL"),
  tools("ann", "composio", "slack"),
  tools("ann", "nobody", "gmail"),
  tools("bob", "composio", "gmail"),
  catalog("ann", { connectorId: "composio" }, { name: "with one" }),
  // Another account of the same app.
  begin("ann", "gmail", "second", { by: "composio", displayName: "Work \u202email" }),
  complete("ann", "second", finished("composio", "ann", "gmail", "ACTIVE", "b@x.example")),
  // And the first one's mailbox once more.
  begin("ann", "gmail", "third"),
  complete("ann", "third", finished("composio", "ann", "gmail", "ACTIVE", " a@X.example ")),
  complete("ann", "third", { name: "given up" }),
  begin("ann", "gmail", "fourth"),
  complete("ann", "fourth", {
    name: "unknown mailbox",
    ...finished("composio", "ann", "gmail", "ACTIVE", 502),
  }),
  complete("ann", "fourth", {
    name: "no mailbox",
    ...finished("composio", "ann", "gmail", "ACTIVE", 403),
  }),
  revoke("ann", "second"),
  revoke("ann", "second", { name: "again" }),
  revoke("bob", "first", { name: "of ann" }),
  revoke("ann", "missing"),
  revoke("ann", "first"),
  revoke("ann", "fourth"),
  // The row of an app that was removed is taken again.
  begin("ann", "gmail", "fifth"),
  begin("ann", "gmail", "sixth", { name: "beside a pending one" }),
  revoke("ann", "fifth", { name: "unfinished" }),
  complete("ann", "fifth", { name: "removed" }),
  revoke("ann", "sixth", { name: "finished", ...finished("composio", "ann", "gmail") }),
  // Apps whose sign-in is another.
  ...[
    ...["clock", "unmanaged", "down", "words", "script", "spaced", "at-once", "nothing", "failing"],
    ...["unnamed", "configured", " Slack ", ""],
  ].map((app) => begin("ann", app, app)),
  complete("ann", "clock"),
  complete("ann", "at-once"),
  complete("ann", "nothing"),
  complete("ann", "failing"),
  complete("ann", "spaced", { name: "failed", ...finished("composio", "ann", "spaced", "FAILED") }),
  begin("ann", "down", "down", { name: "down again" }),
  ...["clock", "at-once", "nothing", "failing", "down", "script", "unnamed"].map((app) =>
    revoke("ann", app),
  ),
  begin("eve", "gmail", "eves", { name: "signed in already" }),
  complete("eve", "eves"),
  begin("eve", "gmail", "eves too"),
  complete("eve", "eves too"),
  begin("ann", "gmail", "nobody's", { by: "nobody" }),
  begin("ann", "gmail", "nobody's too", { by: "mcp" }),
  begin("ann", "gmail", "x".repeat(200)),
  begin("ann", "gmail", " "),
  list("ann", "many"),
  list("eve", "own"),
];

const revoking = [
  revoke("ann", "stuck", {
    ...anew(
      has("stuck", { app: "stuck", ref: own("ann-stuck-1") }),
      at("composio", "ann", "stuck"),
    ),
  }),
  revoke("ann", "unlisted", {
    ...anew(has("unlisted", { app: "down", ref: "down" }), at("composio", "ann", "down")),
  }),
  revoke("ann", "unlisted anywhere", {
    ...anew(
      has("unlisted anywhere", { app: "down", ref: "down" }),
      at("composio", "ann", "down"),
      (world) => refuses(world, "GET /api/v3.1/tool_router/session/trs-<world>-ann/toolkits"),
    ),
  }),
  revoke("ann", "cut thrice", {
    ...anew(
      has("cut thrice", { app: "cut", ref: own("ann-cut-1") }),
      at("composio", "ann", "cut"),
      ...[1, 2, 3].map(
        () => (world) => during(world, "DELETE /api/v3.1/connected_accounts/<world>", () => [0]),
      ),
    ),
  }),
  list("ann", "cut thrice"),
  revoke("ann", "by app", anew(has("by app", { ref: "gmail" }), at("composio", "ann", "gmail"))),
  revoke("ann", "one of two", {
    ...anew(
      has("one of two", { ref: "gmail" }),
      has("other", { ref: null }),
      at("composio", "ann", "gmail"),
    ),
  }),
  revoke("ann", "same account", {
    ...anew(
      ...["same account", "other"].map((name) => has(name, { ref: own("ann-gmail-1") })),
      at("composio", "ann", "gmail"),
    ),
  }),
  revoke("ann", "beside failed", {
    ...anew(has("beside failed"), has("other", { ...ERROR }), at("composio", "ann", "gmail")),
  }),
  revoke("ann", "beside failed one", {
    ...anew(
      has("beside failed one"),
      has("other", { ...ERROR, ref: "x" }),
      at("composio", "ann", "gmail"),
    ),
  }),
  revoke("ann", "of nobody", anew(has("of nobody", { by: "nobody" }))),
  revoke(
    "ann",
    "of nobody ended",
    anew(has("of nobody ended", { by: "nobody", status: "revoked" })),
  ),
  revoke("ann", "in second", { ...anew(has("in second")), headers: within("second") }),
  revoke("ann", "gone", anew(has("gone", { ref: "never-was" }))),
  // Only Pipedream's silence does not say whether the account is gone.
  revoke("ann", "cut", {
    ...anew(
      has("cut", { by: "pipedream", app: "cut", ref: own("ann-cut-1") }),
      at("pipedream", "ann", "cut"),
    ),
  }),
  list("ann", "cut"),
  revoke("ann", "cut by app", {
    ...anew(
      has("cut by app", { by: "pipedream", app: "cut", ref: "cut" }),
      at("pipedream", "ann", "cut"),
    ),
  }),
  revoke("ann", "stuck there", {
    ...anew(
      has("stuck there", { by: "digitalocean", app: "stuck", ref: own("ann-stuck-1") }),
      at("digitalocean", "ann", "stuck"),
    ),
  }),
];

const taken = [
  // The connection is removed or taken by another sign-in while the provider is asked.
  begin("ann", "racing", "removed meanwhile", {
    before: async (world) => {
      await clear(world);
      during(world, "POST /api/v3.1/tool_router/session/trs-<world>-ann/link", () =>
        world.owner.query(`UPDATE "connections" SET "status" = 'revoked' WHERE "userId" = $1`, [
          world.id("ann"),
        ]),
      );
    },
  }),
  begin("ann", "stuck", "removed and stuck", {
    before: async (world) => {
      await clear(world);
      during(world, "POST /api/v3.1/tool_router/session/trs-<world>-ann/link", () =>
        world.owner.query(`DELETE FROM "connections" WHERE "userId" = $1`, [world.id("ann")]),
      );
    },
  }),
  begin("ann", "github", "removed with others", {
    by: "digitalocean",
    before: async (world) => {
      await clear(world);
      during(world, "POST /v2/action-gateway/connections", async () => {
        await world.owner.query(
          `UPDATE "connections" SET "status" = 'revoked' WHERE "userId" = $1`,
          [world.id("ann")],
        );
      });
    },
  }),
  begin("ann", "gmail", "by app and removed", {
    by: "pipedream",
    before: async (world) => {
      await clear(world);
      account(world, "pipedream", "ann", "gmail");
      during(world, "POST /v1/connect/proj parity/tokens", async () => {
        await world.owner.query(
          `UPDATE "connections" SET "status" = 'revoked' WHERE "userId" = $1`,
          [world.id("ann")],
        );
      });
    },
  }),
  begin("ann", "gmail", "by app and undecided", {
    by: "pipedream",
    before: async (world) => {
      await clear(world);
      account(world, "pipedream", "ann", "gmail");
      during(world, "POST /v1/connect/proj parity/tokens", async () => {
        await world.owner.query(`DELETE FROM "connections" WHERE "userId" = $1`, [world.id("ann")]);
        await row(world, "undecided", { by: "pipedream", ref: null, ...PENDING });
      });
    },
  }),
  // The Space stops allowing the app while someone signs in.
  begin("bob", "slack", "not allowed", { ...anew(restricted()) }),
  begin("ann", "slack", "allowed"),
  begin("bob", "slack", "allowed by now"),
  begin("ann", "notion", "blocked"),
  complete("ann", "blocked", finished("composio", "ann", "notion")),
  complete("bob", "bobs blocked", {
    before: async (world) => {
      await row(world, "bobs blocked", {
        ...{ app: "linear", ref: `${world.tag}-bob-linear-1`, ...PENDING },
        userId: world.id("bob"),
      });
      account(world, "composio", "bob", "linear");
    },
  }),
  catalog(
    "bob",
    { connectorId: "composio" },
    {
      name: "with a blocked app",
      before: async (world) => {
        await row(world, "bobs waiting", {
          app: "slack",
          ref: "slack",
          ...PENDING,
          userId: world.id("bob"),
        });
        account(world, "composio", "bob", "slack");
        await policy((world) => ({
          restrictTools: true,
          allowedTools: [`app:${world.id("none")}`],
        }))(world);
      },
    },
  ),
  list("bob", "with a blocked app", { before: policy() }),
];

const reconciled = [
  catalog(
    "ann",
    { connectorId: "composio" },
    {
      name: "finished elsewhere",
      ...anew(
        has("finished", { ref: own("ann-gmail-1"), ...PENDING }),
        has("older", { ref: "other-sign-in", ...PENDING }),
        has("newer", { ref: "another", ...PENDING, updatedAt: new Date() }),
        has("slack", { app: " Slack ", ref: null, ...PENDING }),
        has("slack old", { app: "slack", ...PENDING, updatedAt: ago(2) }),
        has("dead", { app: "notion", ref: own("ann-notion-1") }),
        has("alive", { app: "linear", ref: own("ann-linear-1") }),
        has("unfinished", { app: "googlecalendar", ref: "x", ...PENDING, updatedAt: new Date() }),
        at("composio", "ann", "gmail"),
        at("composio", "ann", "slack"),
        at("composio", "ann", "notion", { status: "EXPIRED" }),
        at("composio", "ann", "linear"),
        at("composio", "ann", "googlecalendar", { status: "INITIATED" }),
      ),
    },
  ),
  list("ann", "after the catalog"),
  complete("ann", "slack", { name: "whose account is not known yet" }),
  catalog("ann", { connectorId: "composio" }, { name: "after the catalog" }),
  catalog("ann", { connectorId: "composio", query: "gmail" }, { name: "looking for one" }),
  catalog(
    "ann",
    { connectorId: "pipedream" },
    {
      name: "finished elsewhere",
      ...anew(
        has("finished", { by: "pipedream", ref: "gmail", ...PENDING }),
        has("older", { by: "pipedream", ref: "gmail", ...PENDING, updatedAt: ago(2) }),
        at("pipedream", "ann", "gmail"),
        at("pipedream", "ann", "slack_v2", { status: "DEAD" }),
      ),
    },
  ),
  complete("ann", "finished", { name: "whose account is not known yet" }),
  catalog(
    "ann",
    { connectorId: "digitalocean" },
    {
      name: "finished elsewhere",
      ...anew(
        has("finished", {
          by: "digitalocean",
          app: "github",
          ref: own("ann-github-1"),
          ...PENDING,
        }),
        has("other", { by: "digitalocean", app: "notion", ref: "gone", ...PENDING }),
        at("digitalocean", "ann", "github"),
        at("digitalocean", "ann", "notion"),
      ),
    },
  ),
  list("ann", "at DigitalOcean"),
];

const shared = [
  share("bob", "gmail", "of bob", { ...anew() }),
  share("ann", "gmail", "mail"),
  list("bob", "a shared one"),
  complete("bob", "mail"),
  revoke("bob", "mail"),
  reconnect("bob", "mail"),
  reconnect("ann", "mail", { name: "unfinished" }),
  complete("dan", "mail", finished("composio", "org:org", "gmail", "ACTIVE", "team@x.example")),
  complete("ann", "mail", { name: "again" }),
  share("ann", "gmail", "mail too", { displayName: "MAIL" }),
  share("ann", "gmail", "mail three", { displayName: "mail" }),
  share("ann", "gmail", "long", { displayName: "x".repeat(80) }),
  share("ann", "gmail", "long too", { displayName: `${"x".repeat(80)}` }),
  complete("ann", "mail too", finished("composio", "org:org", "gmail", "FAILED")),
  complete("ann", "mail three", { name: "unfinished" }),
  list("ann", "several"),
  reconnect("ann", "mail", { name: "that works" }),
  list("bob", "whose account ended", {
    before: async (world) => {
      forget(world, "composio", "org:org");
      account(world, "composio", "org:org", "gmail", { status: "EXPIRED", id: "org-org-gmail-1" });
      await set(world, "mail", { updatedAt: new Date() });
    },
  }),
  reconnect("ann", "mail", { name: "that ended" }),
  reconnect("ann", "mail", { name: "that is signing in" }),
  complete("ann", "mail", finished("composio", "org:org", "gmail")),
  list("ann", "after a new sign-in"),
  revoke("ann", "mail"),
  reconnect("ann", "mail", { name: "that is removed" }),
  share("ann", "clock", "clock"),
  share("ann", "at-once", "at once"),
  complete("ann", "at once"),
  share("ann", "nothing", "nothing"),
  share("ann", "unmanaged", "unmanaged"),
  share("ann", "down", "down"),
  share("ann", "slack", "removed meanwhile", {
    before: (world) =>
      during(world, "POST /api/v3.1/tool_router/session/trs-organization:<world>-org/link", () =>
        world.owner.query(
          `UPDATE "connections" SET "status" = 'revoked' WHERE "organizationId" = $1 AND "provider" = 'slack'`,
          [world.id("org")],
        ),
      ),
  }),
  reconnect("ann", "changed", {
    before: async (world) => {
      await clear(world);
      await row(world, "changed", { ...ofOrganization(world), ...ERROR, ref: "old" });
      during(world, "POST /api/v3.1/tool_router/session/trs-organization:<world>-org/link", () =>
        world.owner.query(`UPDATE "connections" SET "updatedAt" = now() WHERE "id" = $1`, [
          world.id("changed"),
        ]),
      );
    },
  }),
  reconnect("ann", "failed", {
    before: async (world) => {
      await row(world, "failed", {
        ...ofOrganization(world),
        ...ERROR,
        app: "slack",
        ref: "slack",
      });
    },
  }),
  reconnect("ann", "unmanaged one", {
    before: (world) =>
      row(world, "unmanaged one", {
        ...ofOrganization(world),
        ...ERROR,
        app: "unmanaged",
        ref: null,
      }),
  }),
  reconnect("ann", "of nobody", {
    before: (world) => row(world, "of nobody", { ...ofOrganization(world), by: "nobody" }),
  }),
  reconnect("ann", "own", { before: (world) => row(world, "own", ERROR) }),
  tools("bob", "composio", "gmail", {
    name: "shared",
    ...anew(
      has("shared", { org: true, ref: own("org-org-gmail-1") }),
      at("composio", "org:org", "gmail"),
    ),
  }),
  share("ann", "gmail", "in second", { headers: within("second") }),
  list("bob", "in second", { headers: within("second") }),
  begin("ann", "gmail", "own beside shared"),
];

const HOSTED = { by: "pipedream" };
const hosted = (more = {}) => ({
  state: "gmail",
  priorAccountIds: [],
  expiresAt: new Date(NOW + 14_400_000).toISOString(),
  ...more,
});
const ENDED = new Date(NOW - 60_000).toISOString();
const page = (name, { metadata = hosted(), ...extra } = {}) =>
  has(name, { ...HOSTED, org: true, ref: "gmail", ...PENDING, metadata, ...extra });
const pages = [
  share("ann", "gmail", "page", { ...HOSTED, ...anew(at("pipedream", "org:org", "gmail")) }),
  share("ann", "gmail", "page too", HOSTED),
  share("ann", "GMAIL", "page in capitals", HOSTED),
  complete("ann", "page", { name: "too early" }),
  reconnect("ann", "page", { name: "too early" }),
  complete("ann", "page", {
    name: "done",
    before: (world) => account(world, "pipedream", "org:org", "gmail"),
  }),
  list("bob", "a page"),
  share("ann", "gmail", "page two", HOSTED),
  complete("ann", "page two", {
    name: "two at once",
    before: (world) => {
      account(world, "pipedream", "org:org", "gmail");
      account(world, "pipedream", "org:org", "gmail");
    },
  }),
  revoke("ann", "page two", { name: "unfinished" }),
  complete("ann", "page two", { name: "removed" }),
  share("ann", "gmail", "page three", { name: "too early", ...HOSTED }),
  share("ann", "gmail", "page four", {
    name: "after two at once",
    ...HOSTED,
    before: (world) =>
      set(world, "page two", { metadata: hosted({ priorAccountIds: [], expiresAt: ENDED }) }),
  }),
  list("ann", "pages"),
  ...["endless", "insecure", "over"].map((app) => share("ann", app, app, HOSTED)),
  complete("ann", "over", { name: "whose page ended" }),
  share("ann", "over", "over again", HOSTED),
  share("ann", "over", "over once more", {
    ...HOSTED,
    before: (world) => account(world, "pipedream", "org:org", "over"),
  }),
  complete("ann", "over again"),
  share("ann", "down", "down", HOSTED),
  // What earlier pages left.
  share("ann", "gmail", "after one that made an account", {
    ...HOSTED,
    ...anew(
      page("ended", { status: "revoked", metadata: hosted({ expiresAt: ENDED }) }),
      at("pipedream", "org:org", "gmail"),
    ),
  }),
  share("ann", "gmail", "after one whose account is used", {
    ...HOSTED,
    ...anew(
      page("ended", { status: "revoked", metadata: hosted({ expiresAt: ENDED }) }),
      page("used", { status: "connected", ref: own("org-org-gmail-1") }),
      at("pipedream", "org:org", "gmail"),
    ),
  }),
  share("ann", "gmail", "after one that is stuck", {
    ...HOSTED,
    ...anew(page("ended", { status: "revoked", metadata: { state: "gmail" }, updatedAt: ago(1) })),
  }),
  share("ann", "gmail", "after one just removed", {
    ...HOSTED,
    ...anew(
      page("ended", { status: "revoked", metadata: { state: "gmail" }, updatedAt: new Date() }),
    ),
  }),
  ...[
    { priorAccountIds: "none" },
    { priorAccountIds: [4] },
    { expiresAt: "soon" },
    { expiresAt: 4 },
    { priorAccountIds: null },
  ].map((broken, index) =>
    share("ann", "gmail", `after a broken one ${index}`, {
      ...HOSTED,
      ...anew(page("broken", { status: "revoked", metadata: hosted(broken) })),
    }),
  ),
  complete("ann", "broken", {
    ...anew(
      page("broken", { metadata: hosted({ priorAccountIds: {} }) }),
      at("pipedream", "org:org", "gmail"),
    ),
  }),
  revoke("ann", "broken"),
  complete("ann", "without metadata", {
    ...anew(page("without metadata", { metadata: {} }), at("pipedream", "org:org", "gmail")),
  }),
  revoke("ann", "without metadata"),
  complete("ann", "ended with account", {
    ...anew(
      page("ended with account", { metadata: hosted({ expiresAt: ENDED }) }),
      at("pipedream", "org:org", "gmail"),
    ),
  }),
  complete("ann", "ended without", {
    ...anew(page("ended without", { metadata: hosted({ expiresAt: ENDED }) })),
  }),
  reconnect("ann", "ended again", {
    ...anew(page("ended again", { metadata: hosted({ expiresAt: ENDED }) })),
  }),
  reconnect("ann", "failed page", {
    ...anew(
      page("failed page", { ...ERROR, ref: own("org-org-gmail-1") }),
      at("pipedream", "org:org", "gmail", { status: "SICK" }),
    ),
  }),
  list("ann", "whose accounts are sick", {
    ...anew(
      page("sick", { status: "connected", ref: own("org-org-gmail-1") }),
      page("well", { status: "connected", ref: own("org-org-gmail-2") }),
      page("by app", { status: "connected" }),
      at("pipedream", "org:org", "gmail", { status: "SICK" }),
      at("pipedream", "org:org", "gmail"),
    ),
  }),
  reconnect("ann", "sick"),
  reconnect("ann", "well"),
  revoke("ann", "well"),
];

const others = [
  begin("ann", "gmail", "at pipedream", { ...HOSTED, ...anew() }),
  complete("ann", "at pipedream", { name: "too early" }),
  complete("ann", "at pipedream", {
    before: (world) => account(world, "pipedream", "ann", "gmail", { mailbox: "a@x.example" }),
  }),
  begin("ann", "gmail", "at pipedream too", HOSTED),
  complete("ann", "at pipedream too", { name: "too early" }),
  complete("ann", "at pipedream too", {
    before: (world) => account(world, "pipedream", "ann", "gmail", { mailbox: "A@X.example" }),
  }),
  begin("ann", "gmail", "at pipedream three", HOSTED),
  begin("ann", "gmail", "at pipedream four", HOSTED),
  complete("ann", "at pipedream three", {
    before: (world) => account(world, "pipedream", "ann", "gmail", { mailbox: "c@x.example" }),
  }),
  revoke("ann", "at pipedream three", { name: "beside another" }),
  complete("ann", "at pipedream three", { name: "removed" }),
  complete("ann", "at pipedream four"),
  tools("ann", "pipedream", "gmail"),
  tools("ann", "pipedream", "gmail", {
    name: "of one that is sick",
    before: (world) => becomes(world, "pipedream", "ann", "gmail", "SICK"),
  }),
  tools("ann", "pipedream", "gmail", {
    name: "all sick",
    ...anew(
      has("sick", { ...HOSTED, ref: own("ann-gmail-1") }),
      at("pipedream", "ann", "gmail", { status: "SICK" }),
    ),
  }),
  tools("ann", "pipedream", "gmail", { name: "unknown account", ...anew(has("plain", HOSTED)) }),
  ...["insecure", "down", "endless"].map((app) => begin("ann", app, `own ${app}`, HOSTED)),
  begin("ann", "github", "code", { by: "digitalocean", ...anew() }),
  complete("ann", "code", { name: "too early" }),
  complete("ann", "code", finished("digitalocean", "ann", "github")),
  begin("ann", "own", "own client", { by: "digitalocean" }),
  tools("ann", "digitalocean", "github"),
  ...["at-once", "insecure"].map((app) =>
    begin("ann", app, `there ${app}`, { by: "digitalocean" }),
  ),
  complete("ann", "there at-once"),
  revoke("ann", "code"),
  share("ann", "github", "team code", { by: "digitalocean" }),
  complete("ann", "team code", finished("digitalocean", "org:org", "github")),
  list("bob", "team code"),
  revoke("ann", "team code"),
  catalog("ann", {}, { name: "at last" }),
];

const LOCKED = (world) =>
  `SELECT pg_advisory_lock(hashtext('connection-provider'), hashtext('space:${world.id("home")}|user:${world.id("ann")}|connector:composio|provider:gmail'))`;
const KEPT = { provider: "composio", apiKey: " kept-composio " };
const saved = [
  complete("ann", "held", {
    name: "while another one is",
    before: async (world) => {
      await clear(world);
      await row(world, "held", { ref: "gmail", ...PENDING });
      account(world, "composio", "ann", "gmail");
      await world.owner.query(LOCKED(world));
    },
  }),
  complete("ann", "held", {
    name: "once it is free",
    before: (world) => world.owner.query("SELECT pg_advisory_unlock_all()"),
  }),
  ...[
    KEPT,
    { ...KEPT, provider: "pipedream" },
    { ...KEPT, apiKey: "" },
    { provider: "composio" },
    "v2:broken",
    { provider: "composio", apiKey: "bad key" },
    KEPT,
  ].map((config, index) =>
    begin("ann", "slack", `with saved credentials ${index}`, {
      each: configured("composio", config),
      leaves: configured("composio"),
    }),
  ),
  complete("ann", "kept", {
    ...anew(has("kept", { ref: own("ann-gmail-1"), ...PENDING }), at("composio", "ann", "gmail")),
    each: configured("composio", KEPT),
    leaves: configured("composio"),
  }),
  // The credentials change while a removal waits for whoever else is at it.
  revoke("ann", "kept", {
    each: async (world) => {
      await configured("composio", KEPT)(world);
      await world.owner.query(LOCKED(world));
      setTimeout(async () => {
        await configured("composio", { ...KEPT, apiKey: "others" })(world);
        await world.owner.query("SELECT pg_advisory_unlock_all()");
      }, 500);
    },
    leaves: configured("composio"),
  }),
  revoke("ann", "changing", {
    before: async (world) => {
      await clear(world);
      await row(world, "changing", { ref: `${world.tag}-ann-gmail-1` });
      account(world, "composio", "ann", "gmail");
    },
    each: configured("composio", { provider: "composio", apiKey: "bad key" }),
    leaves: configured("composio"),
  }),
  catalog(
    "ann",
    {},
    {
      name: "with bad credentials",
      each: configured("composio", { provider: "composio", apiKey: "bad key" }),
      leaves: configured("composio"),
    },
  ),
  catalog(
    "ann",
    { connectorId: "pipedream" },
    {
      name: "with refused credentials",
      each: configured("pipedream", {
        ...{ provider: "pipedream", clientId: "refused", clientSecret: "s", projectId: "p" },
      }),
      leaves: configured("pipedream"),
    },
  ),
  catalog(
    "ann",
    { connectorId: "digitalocean" },
    {
      name: "with a wrong token",
      each: configured("digitalocean", { provider: "digitalocean", token: "bad-token" }),
      leaves: configured("digitalocean"),
    },
  ),
  list("ann", "at last"),
];

export const steps = [
  ...lists,
  ...composio,
  ...revoking,
  ...taken,
  ...reconciled,
  ...shared,
  ...pages,
  ...others,
  ...saved,
];
export const tables = ["connections", "audit_events", "security_events", "space_policies"];
export const queries = {
  jobs: `SELECT jsonb_build_object('task', task.identifier, 'key', job.key, 'tries', job.max_attempts,
      'payload', job.payload::jsonb - '{__rakazoLog}'::text[],
      'later', CASE WHEN job.run_at > job.updated_at + interval '1 hour' THEN 'hours' ELSE
        (10 * round((extract(epoch FROM job.run_at - job.updated_at) + 2) / 10))::text END) AS row
    FROM graphile_worker._private_jobs AS job
      JOIN graphile_worker._private_tasks AS task ON task.id = job.task_id
    WHERE job.payload::text LIKE '%' || $1 AND task.identifier LIKE 'connection.%'`,
};
