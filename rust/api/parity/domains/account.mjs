import { ago, DAY, NOW } from "../world.mjs";

const at = (call, as, input, extra = {}) => ({
  call,
  as,
  name: `${call} ${as} ${JSON.stringify(input) ?? ""}`,
  input,
  ...extra,
});
const sql =
  (text, ...names) =>
  (world) =>
    world.owner.query(
      text,
      names.map((name) => world.id(name)),
    );
const action = (path, connectionName = "One") =>
  `connection-tool:${JSON.stringify({ connectionId: "c1", path, connectionName })}`;

export async function seed(world) {
  await world.organization("org2", { bob: "admin" });
  await world.space("office", "org2", ["bob"], { isDefault: true });
  await world.session("bob-admin", "bob", "org2");
  await world.session("ann-away", "ann", "other");
  await world.session("ann-2", "ann", "org");

  const event = (name, extra = {}) =>
    world.insert("audit_events", {
      id: world.id(`event-${name}`),
      organizationId: world.id("org"),
      actorType: "user",
      actorId: world.id("ann"),
      actorLabel: "Ann_1",
      action: "bot.created",
      outcome: "success",
      createdAt: ago(3),
      ...extra,
    });
  for (let index = 0; index < 6; index += 1) await event(`tie-${index}`);
  await event("bob", {
    actorId: world.id("bob"),
    actorLabel: "annx1",
    spaceId: world.id("home"),
    spaceName: "Home",
    outcome: "denied",
    targetType: "bot",
    targetId: "b",
    targetLabel: "B",
    runId: "r",
    threadId: "t",
    ip: "10.0.0.1",
    userAgent: "agent",
    metadata: { 2: "b", 1: true, z: null, a: 1.5 },
    createdAt: ago(2),
  });
  await event("odd", {
    actorType: "ghost",
    outcome: "maybe",
    metadata: { kept: "x", list: "y", deep: { a: 1 } },
    createdAt: ago(1),
  });
  await event("list", { metadata: "[1]", createdAt: ago(0.5) });
  await event("elsewhere", { organizationId: world.id("org2") });

  for (const [index, effect] of ["always_allow", "deny"].entries())
    await world.insert("user_action_approval_rules", {
      id: world.id(`rule-${effect}`),
      userId: world.id("ann"),
      effect,
      matchKind: "tool",
      matchValue: `Tool_${index}`,
      createdAt: new Date(NOW - 2 * DAY + index),
    });
  // A target an older release left two rules for.
  for (const [index, effect] of ["deny", "require_approval"].entries())
    await world.insert("user_action_approval_rules", {
      id: world.id(`twice-${effect}`),
      userId: world.id("ann"),
      effect,
      matchKind: "site",
      matchValue: index ? "example.com" : "Example.com",
      createdAt: new Date(NOW - DAY + index),
    });
}

const set = (as, effect, matchKind, matchValue, extra = {}, step = {}) =>
  at("approvalRules/set", as, { effect, matchKind, matchValue, ...extra }, step);
const target = (scope, space = "home") => ({ expectedTarget: { scope, spaceId: space } });
/** Names the Space of an expected target in the world the step runs in. */
const seen = (step) => ({
  ...step,
  input: (world) => {
    const { expectedTarget, id, ...input } = step.input;
    return {
      ...input,
      ...(id && { id: world.saved[id] ?? world.id(id) }),
      ...(expectedTarget && {
        expectedTarget: { ...expectedTarget, spaceId: world.id(expectedTarget.spaceId) },
      }),
    };
  },
});
const remove = (as, id, extra = {}, step = {}) =>
  seen(at("approvalRules/remove", as, { id, ...extra }, step));
// Neither API asks the database for an order.
const listing = (step) => ({ unordered: true, ...step });
const list = (as, scope, step) => at("approvalRules/list", as, scope && { scope }, listing(step));
const effective = (as, step) => at("approvalRules/effective", as, {}, listing(step));
const override = (enabled) =>
  at("spaceSettings/setOverride", "ann", { setting: "confirmations", enabled });
const policy = (text) => sql(`UPDATE "organization" SET ${text} WHERE "id" = $1`, "org");
const events = (as, input = {}, step = {}) =>
  at("audit/events", as, input, {
    ...step,
    input: (world) => {
      const given = { ...input };
      for (const key of ["spaceId", "actorId", "cursor"])
        if (given[key]) given[key] = world.id(given[key]);
      return given;
    },
  });

const rules = [
  effective("ann"),
  list("ann"),
  list("ann", "space"),
  list("bob"),
  set("ann", "deny", "tool", "tool_0"),
  set("ann", "deny", "tool", "tool_0"),
  set("ann", "deny", "tool", "TOOL_0"),
  set("ann", "deny", "site", "Example.com"),
  set("ann", "always_allow", "connection_tool", action("tools.A")),
  set("ann", "deny", "connection_tool", action("tools.a")),
  set("ann", "deny", "connection_tool", action("tools.A", "Two")),
  set("ann", "deny", "connection_tool", "connection-tool:{}"),
  set("ann", "always_allow", "tool", " Place_Call "),
  set("ann", "always_allow", "tool", "mcp.mcp__a__resume.3"),
  set("ann", "always_allow", "connector", "place_call"),
  set(
    "ann",
    "deny",
    "tool",
    "place_call",
    {},
    {
      save: (world, rule) => {
        world.saved.call = rule.id;
      },
    },
  ),
  set("ann", "deny", "tool", "  "),
  list("ann"),
  seen(set("ann", "deny", "tool", "a", target("account"))),
  seen(set("ann", "deny", "tool", "b", target("space"))),
  seen(set("ann", "deny", "tool", "c", target("account", "away"))),
  seen(set("ann", "deny", "tool", "d", { scope: "space", ...target("account") })),
  set("ann", "deny", "tool", "e", { scope: "space" }),
  list("ann", "space"),
  override(true),
  effective("ann"),
  set("ann", "always_allow", "tool", "f"),
  seen(set("ann", "require_approval", "tool", "F", target("space"))),
  seen(set("ann", "deny", "tool", "g", target("account"))),
  set("ann", "deny", "tool", "h", { scope: "account" }),
  list("ann"),
  list("ann", "account"),
  remove("ann", "call"),
  remove("ann", "call", { scope: "account" }),
  remove("ann", "call", target("space")),
  override(false),
  remove("ann", "missing"),
  remove("ann", "missing", target("account")),
  remove("ann", "rule-deny", target("account")),
  remove("bob", "rule-always_allow"),
  {
    ...effective("ann"),
    name: "no permanent approvals",
    before: policy(`"allowPermanentApprovals" = false`),
  },
  list("ann"),
  set("ann", "always_allow", "tool", "i"),
  set("ann", "deny", "tool", "i"),
  {
    ...effective("ann"),
    name: "never asked",
    before: async (world) => {
      await policy(`"allowPermanentApprovals" = true`)(world);
      await world.insert("user_action_auto_review_preferences", {
        userId: world.id("ann"),
        enabled: true,
        skipApprovals: true,
        updatedAt: ago(1),
      });
    },
  },
  { ...effective("ann"), name: "may not go unasked", before: policy(`"allowNeverAsk" = false`) },
  {
    ...effective("ann"),
    name: "reviewed",
    before: sql(
      `UPDATE "user_action_auto_review_preferences" SET "skipApprovals" = false WHERE "userId" = $1`,
      "ann",
    ),
  },
];

const log = [
  events("ann", { limit: 4 }),
  events("ann", { limit: 4, cursor: "event-tie-3" }),
  events("ann", { limit: 500, to: ago(0.1).toISOString() }),
  events("ann", { cursor: "event-elsewhere" }),
  events("ann", { cursor: "missing" }),
  events("bob"),
  events("bob", { actorId: "ann" }),
  events("bob-admin"),
  events("ann-away"),
  events("cat"),
  events("ann", { actorId: "bob" }),
  events("ann", { spaceId: "home", outcome: "denied" }),
  events("ann", { actorLabel: "ANN_1", to: ago(0.1).toISOString() }),
  events("ann", {
    action: "bot.created",
    from: ago(2.5).toISOString(),
    to: ago(1.5).toISOString(),
  }),
  events("ann", { limit: 0 }),
  events("ann", { action: "a\u0000" }),
];

const trust = (as, url) => at("trustedLinkSites/trust", as, { url });
const sites = [
  trust("ann", "https://docs.example.com/a?b=c"),
  trust("ann", " http://www.example.com "),
  trust("ann", "https://alice.github.io"),
  trust("ann", "http://127.0.0.1:8080"),
  trust("ann", "mailto:a@example.com"),
  trust("ann", "nothing"),
  trust("bob", "https://b.co.uk"),
  at("trustedLinkSites/list", "ann"),
  at("trustedLinkSites/remove", "ann", { site: "example.com" }),
  at("trustedLinkSites/remove", "ann", { site: "b.co.uk" }),
  at("trustedLinkSites/list", "ann"),
  at("trustedLinkSites/list", "bob"),
];

const push = (as, token, extra) => at("notifications/registerPush", as, { token, ...extra });
const phone = "6f0c1b5e-3a51-4b57-9d57-0f5a3c1e7a11";
const tablet = "0b8b1f0a-52c4-4d8f-8f0e-5a9f1c2d3e44";
const ring = (as, input, step) =>
  at("notifications/registerCallPush", as, { deviceId: phone, platform: "ios", ...input }, step);
/** Each world has tokens of its own, since a token has one owner in the whole database. */
const own = (step) => {
  const { input } = step;
  return {
    ...step,
    input: (world) => {
      const given = { ...input };
      const tag = Buffer.from(world.tag).toString("hex");
      if (given.token) given.token = `${given.token}-${world.tag}`;
      if (given.expoToken) given.expoToken = `${given.expoToken}-${world.tag}`;
      if (given.voipToken) given.voipToken = given.voipToken.repeat(64).slice(0, 64) + tag;
      if (given.deviceId)
        given.deviceId = given.deviceId.slice(0, -12) + tag.padEnd(12, "0").slice(0, 12);
      return given;
    },
  };
};
const devices = [
  push("ann", "ExponentPushToken[one]"),
  push("ann", "ExponentPushToken[two]", { presentation: "android_sender" }),
  push("ann", "ExponentPushToken[two]"),
  push("ann-2", "ExponentPushToken[three]"),
  push("bob", "ExponentPushToken[three]"),
  push("ann", "has space"),
  ring("ann", { expoToken: "expo-one" }),
  // Read back by the other API, which adds to what this one stored.
  ring("ann", { voipToken: "a", voipAppId: "dev.example.app" }, { crossed: true }),
  ring("ann", { voipToken: "b" }),
  ring("bob", { platform: "android", expoToken: "expo-two" }),
  ring("ann", { deviceId: tablet, expoToken: "expo-two" }),
  ring("ann", { deviceId: "none", expoToken: "expo-two" }),
  ring("ann", {}),
].map(own);

export const steps = [
  ...["deployment/get", "security/events"].map((call) => at(call, "ann")),
  at("deployment/update", "ann", {}),
  ...rules,
  ...log,
  ...sites,
  ...devices,
  at("notifications/followWorkActivity", "ann", {}),
  at("notifications/followWorkActivity", "ann", { token: "a".repeat(64) }),
  at("notifications/registerWorkActivityStarts", "ann", { token: "a".repeat(64) }),
  at("notifications/registerDesktopPush", "ann", { token: "a".repeat(64) }),
  at("notifications/unregisterPush", "ann-2"),
  at("notifications/unregisterPush", "bob"),
];

export const tables = [
  "user_action_approval_rules",
  "action_approval_rules",
  "trusted_link_sites",
  "push_registrations",
  "call_push_devices",
  "security_events",
];
