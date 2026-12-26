// Signing in to tool servers and out of them again. The servers are the fake proxy's.
import { text } from "../../blocks.mjs";
import * as shared from "../../chats.mjs";
import {
  allows,
  assign,
  clientsRow,
  defaultClients,
  ofOrganization,
  policy,
  restricted,
  server,
  within,
} from "../../integrations.mjs";
import { at, open, requests as seen, signsInAt } from "../../tool-servers.mjs";
import { ago } from "../../world.mjs";

const { bot, chats, run, said } = shared;
const json = (value) => JSON.stringify(value);
const signedIn = (world, name, extra) => ({
  oauth: {
    tokens: { access_token: "good-old", token_type: "Bearer", refresh_token: "renews" },
    clientInformation: { client_id: "client-old", redirect_uris: ["https://a.example/other"] },
    discoveryState: { authorizationServerUrl: signsInAt(world, name) },
    ...extra,
  },
});
const HI = said("ann", text("Hi"));
const card = (world, name, status = "pending") => ({
  ...{ kind: "mcp_approval", serverId: world.id(name), serverName: name, status },
  transport: "streamable_http",
});
const asks =
  (name, status, person = "ann") =>
  (_, world) => ({
    messages: [HI, bot(card(world, name, status), { run: "run" })],
    runs: { run: run("completed", { source: 0, person }) },
  });
const ALL = {
  asks: asks("usual"),
  "asks too": asks("signed in"),
  dismissed: asks("signed in", "dismissed"),
  "of bob": asks("signed in", "pending", "bob"),
  "asks last": asks("usual again"),
  private: { ...asks("signed in"), owner: { conversationMode: "private" } },
};
const home = chats({ space: "home", owner: "ann", all: ALL });
const chat = (name) => home.named(name);
/** The kinds that a server of ann's is of, which are their names. */
const KINDS = [
  ...["usual", "open", "keyed", "closed", "unregistered", "refuses-web", "ungranted", "fragile"],
  ...["unlucky", "pageless", "down", "missing", "forbidden", "page", "moved"],
];

export async function seed(world) {
  await world.space("second", "org", ["ann", "bob"]);
  await world.person("dan");
  await world.insert("member", {
    ...{ id: world.id("org-dan"), organizationId: world.id("org"), userId: world.id("dan") },
    ...{ role: "admin", createdAt: ago(2) },
  });
  await world.session("dan", "dan", "org");
  const sealed = await home.seed(world);
  await world.bot("bobs-bot", "bob");

  const own = (name, kind, extra = {}) =>
    server(world, name, { endpoint: `${at(world, kind)}/mcp`, ...extra });
  for (const kind of KINDS) await own(kind, `${kind}-again-own`);
  await own("usual again", "usual-again-last");
  await own("bobs", "usual-again-bobs", {
    userId: world.id("bob"),
    owner: { userId: world.id("bob") },
  });
  await own("signed in", "usual-again-in", { holds: signedIn(world, "usual-again-in") });
  await own("signed out", "usual-again-out", {
    holds: signedIn(world, "usual-again-out", { tokens: undefined }),
  });
  await own("ended", "ungranted-again-ended", {
    holds: signedIn(world, "ungranted-again-ended", {
      tokens: { access_token: "old", token_type: "Bearer", refresh_token: "ended" },
    }),
  });
  await own("lapsed", "usual-again-lapsed", {
    holds: signedIn(world, "usual-again-lapsed", {
      tokens: {
        ...{ access_token: "good-old", token_type: "Bearer", refresh_token: "renews" },
        expires_in: 60,
      },
      obtainedAt: 1_700_000_000_000,
    }),
  });
  await own("bearer", "keyed-again-bearer", { holds: { secret: "good-key" } });
  await own("bearer of usual", "usual-again-bearer", { holds: { secret: "bad-key" } });
  await own("client", "closed-again-client", {
    holds: { oauthClient: { client_id: "own", client_secret: "own-secret", scope: "x" } },
  });
  await own("bound client", "closed-again-bound", {
    holds: {
      oauthClient: {
        ...{ client_id: "own", authorization_params: "prompt=consent&x=1" },
        authorization_server: signsInAt(world, "closed-again-bound"),
      },
    },
  });
  await own("client elsewhere", "closed-again-foreign", {
    holds: {
      oauthClient: { client_id: "own", authorization_server: signsInAt(world, "usual") },
    },
  });
  await own("default client", "closed-again-default");
  await own("off", "usual-again-off", { enabled: false });
  await own("unreadable", "usual-again-unreadable", { holds: "nothing" });
  await own("elsewhere", "usual-again-elsewhere", { spaceId: world.id("second") });
  await own("everywhere", "usual-again-everywhere", {
    ...{ spaceId: world.id("second"), allSpaces: true },
  });
  await own("changes", "usual-again-changes");
  await own("goes", "usual-again-goes");
  await own("ends", "usual-again-ends");
  await own("of plugin", "usual-again-plugin", { installId: null });
  await own("account", "usual-again-in", { accountOfId: world.id("signed in") });
  const org = ofOrganization(world);
  await own("shared", "usual-again-shared", org);
  await own("shared open", "open-again-shared", org);
  await own("shared in", "usual-again-shared-in", {
    ...{ ...org, owner: org, holds: signedIn(world, "usual-again-shared-in") },
  });
  await own("shared nowhere", "usual-again-nowhere", { ...org, organizationWide: false });
  const local = { transport: "stdio", endpoint: null, command: "npx" };
  await server(world, "local", {
    ...local,
    holds: {
      env: { TOKEN: "$" + "{oauth.access_token}" },
      oauthClient: { client_id: "c", authorization_server: signsInAt(world, "usual-again-local") },
    },
  });
  await server(world, "local without", local);
  await assign(world, chat("asks"), "signed in");
  await world.seal(sealed);
  for (const [name, person, minutes] of [
    ["old", "ann", 11],
    ["broken", "ann", 1],
    ["of-bob", "bob", 1],
  ])
    await world.insert("mcp_oauth_sessions", {
      ...{ id: world.id(`sign-in-${name}`), userId: world.id(person), spaceId: world.id("home") },
      ...{ serverId: world.id("usual"), oauthCiphertext: "none" },
      ...{ endpoint: `${at(world, "usual-again-own")}/mcp`, redirectUri: "https://app.example/x" },
      createdAt: new Date(Date.now() - minutes * 60_000),
    });
}

const call = (path, as, input, extra = {}) => ({
  ...{ call: `mcp/oauth/${path}`, as, input, goesOn: 250, unorderedLog: true },
  ...extra,
  name: `${path} ${as} ${extra.name ?? ""}`,
});
const begin = (as, id, input = {}, extra = {}) =>
  call(
    "begin",
    as,
    (world) => ({
      serverId: world.id(id),
      ...(typeof input === "function" ? input(world) : input),
    }),
    {
      save(world, answer) {
        if (!answer?.sessionId) return;
        world.saved ??= {};
        world.saved[id] = answer.sessionId;
      },
      ...extra,
      name: `${id} ${typeof input === "function" ? "" : json(input)} ${extra.name ?? ""}`,
    },
  );
const complete = (as, id, input = {}, extra = {}) =>
  call(
    "complete",
    as,
    (world) => {
      const session = world.saved?.[id] ?? world.id(id);
      return { sessionId: session, state: session, code: "code-1", ...input };
    },
    { ...extra, name: `${id} ${json(input)} ${extra.name ?? ""}` },
  );
const disconnect = (as, id, extra = {}) =>
  call("disconnect", as, (world) => ({ serverId: world.id(id) }), { name: id, ...extra });
const both = (as, id, input, extra) => [begin(as, id, input, extra), complete(as, id)];
const from = (name) => (world) => ({
  card: {
    botId: home.part(world, name),
    threadId: home.part(world, name, "chat"),
    messageId: home.part(world, name, 1),
  },
});
const DEFAULTS = (world) =>
  clientsRow(
    json({
      [signsInAt(world, "closed-again-default")]: {
        ...{ client_id: "everyones", client_secret: "everyones-secret" },
        servers: [at(world, "closed-again-default")],
      },
    }),
  );

export const steps = [
  ...KINDS.flatMap((kind) => both("ann", kind)),
  ...both("ann", "signed in"),
  ...both("ann", "signed out"),
  ...both("ann", "ended"),
  ...both("ann", "lapsed"),
  ...both("ann", "bearer"),
  ...both("ann", "bearer of usual"),
  ...both("ann", "client"),
  ...both("ann", "bound client"),
  ...both("ann", "client elsewhere"),
  begin("ann", "default client", {}, { name: "without one" }),
  {
    ...begin("ann", "default client", {}, { name: "with one" }),
    each: (world) => defaultClients(DEFAULTS(world))(world),
    leaves: defaultClients(),
  },
  {
    ...complete("ann", "default client"),
    each: (world) => defaultClients(DEFAULTS(world))(world),
    leaves: defaultClients(),
  },
  ...both("ann", "off"),
  ...both("ann", "unreadable"),
  ...both("ann", "elsewhere"),
  ...both("ann", "elsewhere", {}, { headers: within("second"), name: "from there" }),
  ...both("ann", "everywhere"),
  ...both("ann", "account"),
  ...both("ann", "local"),
  ...both("ann", "local without"),
  begin("ann", "nothing"),
  begin("bob", "usual"),
  ...both("bob", "bobs"),

  // What the app that asks says of itself.
  begin("ann", "usual again", { client: "mobile" }),
  begin("ann", "usual again", { client: "desktop", capturesLoopback: true }),
  begin("ann", "usual again", {
    client: "exact",
    redirectUri: "https://app.example/mcp/oauth/callback",
  }),
  begin("ann", "usual again", { redirectUri: "https://app.example/other" }),
  begin("ann", "usual again", (world) => ({
    expectedEndpoint: `${at(world, "usual-again-last").toUpperCase()}/mcp`,
  })),
  begin("ann", "usual again", { expectedEndpoint: "https://elsewhere.example/mcp" }),
  begin("ann", "refuses-web", { client: "desktop", capturesLoopback: true }),
  complete("ann", "refuses-web"),

  // Answers that lead nowhere.
  complete("ann", "sign-in-old"),
  complete("ann", "sign-in-broken"),
  complete("ann", "sign-in-of-bob"),
  begin("ann", "changes"),
  complete("ann", "changes", { state: "another" }),
  complete("bob", "changes"),
  complete("ann", "changes", {}, { headers: within("second") }),
  complete(
    "ann",
    "changes",
    {},
    {
      before: (world) =>
        world.owner.query(
          `UPDATE "mcp_servers" SET "endpoint" = $2, "revision" = 7 WHERE "id" = $1`,
          [...[world.id("changes"), `${at(world, "usual-again-changed")}/mcp`]],
        ),
    },
  ),
  begin("ann", "goes"),
  complete(
    "ann",
    "goes",
    {},
    {
      before: (world) =>
        world.owner.query(`DELETE FROM "mcp_servers" WHERE "id" = $1`, [world.id("goes")]),
    },
  ),
  begin("ann", "ends"),
  disconnect("ann", "ends"),
  complete("ann", "ends"),

  // Those of the organization.
  ...both("bob", "shared"),
  begin("bob", "shared open"),
  begin("bob", "shared in"),
  ...both("ann", "shared"),
  ...both("ann", "shared open"),
  ...both("ann", "shared nowhere"),
  begin("bob", "shared", {}, { name: "that is signed in" }),

  // With a bot that waits for it, or its card.
  begin("ann", "signed in", (world) => ({ botId: world.id(chat("asks too")) }), { name: "a bot" }),
  begin("ann", "usual again", (world) => ({ botId: world.id(chat("asks last")) }), { name: "bot" }),
  complete("ann", "usual again", {}, { name: "for a bot" }),
  begin("ann", "signed in", (world) => ({ botId: world.id("bobs-bot") }), { name: "bobs bot" }),
  begin("ann", "signed in", (world) => ({ botId: world.id("no-bot") }), { name: "no bot" }),
  begin("ann", "signed in", from("asks too"), { name: "from a card" }),
  begin("ann", "signed in", from("asks"), { name: "from another's card" }),
  begin("ann", "signed in", from("of bob"), { name: "from bobs card" }),
  begin("ann", "signed in", from("dismissed"), { name: "from a dismissed card" }),
  begin("bob", "signed in", from("asks too"), { name: "from ann's card" }),
  disconnect("ann", "usual"),
  begin("ann", "usual", (world) => ({ client: "exact", ...from("asks")(world) }), {
    name: "exact",
  }),
  complete("ann", "usual", {}, { name: "for the card" }),

  // Signing out.
  disconnect("ann", "signed in"),
  disconnect("ann", "signed in"),
  disconnect("ann", "bearer"),
  disconnect("ann", "open"),
  disconnect("ann", "bound client"),
  disconnect("ann", "unreadable"),
  disconnect("ann", "local"),
  disconnect("ann", "off"),
  disconnect("ann", "everywhere"),
  disconnect("ann", "elsewhere"),
  disconnect("ann", "nothing"),
  disconnect("bob", "usual"),
  disconnect("bob", "shared in"),
  disconnect("dan", "shared in"),
  disconnect("ann", "shared"),

  // What the Space and the organization allow.
  begin("ann", "usual again", {}, { before: restricted(["mcp", "usual"]), name: "not allowed" }),
  begin("ann", "usual", {}, { name: "allowed" }),
  begin("ann", "changes", {}, { before: policy(), name: "before it is not" }),
  complete("ann", "changes", {}, { before: restricted(["mcp", "usual"]), name: "allows it" }),
  begin("ann", "usual again", {}, { before: allows(false, true, true), name: "none of their own" }),
  begin("ann", "shared", {}, { before: policy(), name: "the organization's" }),
  begin("ann", "usual", {}, { before: allows(true, true, true), name: "their own again" }),
  { call: "mcp/servers/list", as: "ann", name: "list at the end", before: open },
];

export const tables = [
  ...["mcp_oauth_sessions", "bot_mcp_servers", "secrets", "space_policies", "audit_events"],
  ...["security_events", "mcp_servers", ...shared.tables],
];
export const { queries } = shared;
export const requests = (world) => [...shared.requests(world), ...seen(world)];
