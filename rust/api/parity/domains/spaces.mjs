import { createHash } from "node:crypto";
import { ago, DAY, NOW } from "../world.mjs";

const at = (call, as, input, extra = {}) => ({
  call,
  name: `${call} ${as} ${JSON.stringify(input)}`,
  as,
  input: (world) => {
    const given = { ...input };
    for (const key of ["spaceId", "userId", "organizationId"])
      if (given[key]) given[key] = world.id(given[key]);
    if (given.token?.startsWith("saved:")) given.token = world.saved[given.token.slice(6)];
    else if (given.token) given.token = world.id(given.token);
    if (given.email?.startsWith("of:"))
      given.email = `${world.id(given.email.slice(3)).toUpperCase()}@Example.com`;
    if (given.emails)
      given.emails = given.emails.map((name) =>
        name.includes("@") ? name : `${world.id(name)}@example.com`,
      );
    return given;
  },
  ...extra,
});
const sql =
  (text, ...names) =>
  (world) =>
    world.owner.query(
      text,
      names.map((name) => world.id(name)),
    );

async function outsider(world, name, extra = {}) {
  await world.person(name, extra);
  await world.organization(`${name}s`, { [name]: "owner" });
  await world.space(`${name}-home`, `${name}s`, [name], { isDefault: true });
  await world.session(name, name, `${name}s`);
}

const link = (world, name, space, extra = {}) =>
  world.insert("space_invites", {
    id: world.id(`link-${name}`),
    spaceId: world.id(space),
    tokenHash: createHash("sha256").update(world.id(name)).digest("hex"),
    createdByUserId: world.id("ann"),
    expiresAt: new Date(NOW + DAY),
    ...extra,
  });

export async function seed(world) {
  await world.owner.query(
    `UPDATE "space_members" SET "role" = 'owner' WHERE "userId" = $1 AND "organizationId" = $2`,
    [world.id("ann"), world.id("org")],
  );
  for (const person of ["dan", "eve", "fay"]) await outsider(world, person);
  await outsider(world, "ivy", { emailVerified: false });
  // Bob owns a Space without managing the organization.
  await world.space("bobs", "org", ["bob"]);
  await world.space("team", "org", ["ann"], { name: "Team" });
  await world.space("going", "org", ["ann"], { deletingAt: ago(1) });
  await world.owner.query(
    `UPDATE "space_members" SET "role" = 'owner' WHERE "id" IN ($1, $2, $3)`,
    ["bobs-bob", "team-ann", "going-ann"].map((name) => world.id(name)),
  );
  await world.session("ann-away", "ann", "other");
  await link(world, "to-team", "team");
  await link(world, "to-team-2", "team");
  await link(world, "to-home", "home");
  await link(world, "to-paused", "paused");
  await link(world, "to-going", "going");
  await link(world, "late", "team", { expiresAt: ago(1) });
  await link(world, "used", "team", { acceptedAt: ago(1), acceptedByUserId: world.id("ann") });

  // What an account's settings copy into a Space.
  const credential = (table, name, extra = {}) =>
    world.insert(table, {
      id: world.id(name),
      userId: world.id("ann"),
      provider: "p",
      secretId: world.id(`secret-${name}`),
      updatedAt: ago(1),
      ...extra,
    });
  await credential("user_voice_credentials", "voice");
  await credential("user_voice_credentials", "voice-2");
  await credential("user_model_credentials", "model", { label: "Key" });
  for (const [index, name] of ["voice", "voice-2"].entries())
    await world.insert("user_voice_preferences", {
      userId: world.id("ann"),
      credentialId: world.id(name),
      voiceId: name,
      speechModel: index ? null : "s",
      isDefault: index === 0,
      updatedAt: ago(1),
    });
  for (const position of [0, 1])
    await world.insert("user_model_role_choices", {
      userId: world.id("ann"),
      role: "chat",
      position,
      provider: "p",
      modelId: `m${position}`,
      thinkingLevel: position ? "high" : null,
      credentialId: position ? null : world.id("model"),
    });
  for (const matchValue of ["one", "two"])
    await world.insert("user_action_approval_rules", {
      id: world.id(`rule-${matchValue}`),
      userId: world.id("ann"),
      effect: "allow",
      matchKind: "tool",
      matchValue,
    });
  await world.insert("user_action_auto_review_preferences", {
    userId: world.id("ann"),
    enabled: true,
    updatedAt: ago(1),
  });
  await world.insert("vault_credentials", {
    id: world.id("login"),
    userId: world.id("ann"),
    spaceId: world.id("home"),
    name: "login",
    origin: "https://a.example",
    auth: {},
    ciphertext: "x",
    updatedAt: ago(1),
  });
}

const create = (as, name) => at("spaces/create", as, { name });
const rename = (as, spaceId, name) => at("spaces/rename", as, { spaceId, name });
const people = (as, spaceId, extra) => at("spaces/members/list", as, { spaceId }, extra);
const enroll = (as, spaceId, spaceName, enabled) =>
  at("spaces/members/setEnrollment", as, { spaceId, spaceName, enabled });
const add = (as, spaceId, userId, extra) =>
  at("spaces/members/add", as, { spaceId, userId }, extra);
const invite = (as, spaceId, email, extra) =>
  at("spaces/invites/create", as, { spaceId, ...(email && { email }) }, extra);
const preview = (as, token, extra) => at("spaces/invites/preview", as, { token }, extra);
const accept = (as, token, extra) => at("spaces/invites/accept", as, { token }, extra);
const cancel = (as, spaceId) => at("spaces/invites/cancel", as, { spaceId });
const overrides = (as) => ({ call: "spaceSettings/overrides", as });
const set = (as, setting, enabled) => at("spaceSettings/setOverride", as, { setting, enabled });
const join = (as, email, extra) =>
  at("organizations/invitations/create", as, { organizationId: "org", email }, extra);
const joinMany = (as, emails, extra) =>
  at("organizations/invitations/createMany", as, { organizationId: "org", emails }, extra);
const keep = (name) => (world, answer) => {
  world.saved[name] = answer.url.split("/").at(-1);
};
const policy = (text) => sql(`UPDATE "organization" SET ${text} WHERE "id" = $1`, "org");

export const steps = [
  create("ann", " First \u202eone "),
  create("bob", "By a member"),
  // From a Space they are a guest in, it goes in their own organization.
  create("ann-away", "From elsewhere"),
  create("ann", "!!!"),
  create("ann", "x".repeat(61)),
  create("ann", ""),
  create("dan", "Mine"),
  {
    ...create("dan", "While leaving"),
    before: sql(`UPDATE "spaces" SET "deletingAt" = now() WHERE "id" = $1`, "dan-home"),
  },
  {
    ...create("dan", "While staying"),
    before: sql(`UPDATE "spaces" SET "deletingAt" = NULL WHERE "id" = $1`, "dan-home"),
  },
  {
    ...create("eve", "Too many"),
    before: async (world) => {
      for (let index = 0; index < 31; index += 1)
        await world.space(`eve-${index}`, "eves", ["eve"]);
    },
  },

  rename("ann", "team", " Te\u202eam "),
  rename("ann", "home", "Home"),
  rename("bob", "home", "Mine now"),
  rename("ann", "team", "aB3dE5fG7hJ9kL1mN3pQ5r"),
  rename("ann", "paused", "Paused"),
  rename("ann", "going", "Going"),
  rename("ann", "away", "Away"),
  rename("cat", "home", "Not theirs"),
  rename("ann", "missing", "Nothing"),
  {
    ...rename("ann", "team", "Team"),
    name: "a name without a control",
  },

  ...["ann", "bob", "cat"].map((as) => people(as, "home")),
  people("ann", "team"),
  people("bob", "bobs"),
  people("ann", "away"),
  people("cat", "away"),
  people("cat", "private"),
  people("ann", "paused"),
  people("ann", "missing"),

  add("ann", "team", "bob"),
  add("ann", "team", "bob"),
  add("bob", "team", "phone"),
  add("ann", "team", "cat"),
  add("ann", "team", "missing"),
  add("ann", "going", "bob"),
  add("cat", "private", "ann"),
  add("cat", "team", "phone"),
  add("ann", "home", "gone"),
  {
    ...add("ann", "team", "phone"),
    name: "somebody with too many Spaces",
    before: async (world) => {
      for (let index = 0; index < 31; index += 1)
        await world.space(`full-${index}`, "org", ["phone"]);
    },
  },
  people("ann", "team"),

  enroll("ann", "home", "Home", true),
  enroll("ann", "team", "Other", true),
  enroll("bob", "bobs", "Space bobs", true),
  enroll("bob", "bobs", "Space bobs", false),
  enroll("bob", "team", "Team", true),
  { ...enroll("ann", "team", "Team", true), name: "sharing with somebody who has no room" },
  {
    ...enroll("ann", "team", "Team", true),
    before: sql(`DELETE FROM "spaces" WHERE "id" IN ($1, $2)`, "full-0", "full-1"),
  },
  enroll("ann", "team", "Team", true),
  people("ann", "team"),
  enroll("ann", "team", "Team", false),
  enroll("ann", "going", "Space going", true),
  {
    ...enroll("ann", "team", "Team", true),
    name: "too many shared Spaces",
    before: async (world) => {
      for (let index = 0; index < 31; index += 1)
        await world.space(`shared-${index}`, "org", [], { enrollOrganizationMembers: true });
    },
  },

  invite("ann", "team", undefined, {
    save: keep("fresh"),
    before: sql(`DELETE FROM "spaces" WHERE "id" LIKE $1`, "shared-%"),
  }),
  invite("ann", "team", "someone@example.com"),
  invite("bob", "team"),
  invite("cat", "team"),
  invite("ann", "going"),
  invite("ann", "team", "not an address"),
  preview("dan", "saved:fresh"),
  accept("dan", "saved:fresh", { crossed: true }),
  accept("dan", "saved:fresh"),
  preview("dan", "saved:fresh"),
  accept("eve", "saved:fresh"),
  ...["to-team", "to-paused", "to-going", "late", "used", "missing"].map((token) =>
    preview("eve", token),
  ),
  preview("ann", "used"),
  preview("bob", "to-team"),
  accept("bob", "to-team"),
  accept("eve", "to-paused"),
  accept("eve", "late"),
  {
    ...preview("eve", "to-team"),
    name: "an organization without guests",
    before: policy(`"allowGuests" = false`),
  },
  accept("eve", "to-team"),
  invite("ann", "team", "eve@elsewhere.example"),
  invite("ann", "team", "of:bob"),
  {
    ...preview("eve", "to-team"),
    name: "an organization with domains",
    before: policy(`"allowGuests" = true, "allowedDomains" = '{b.example}'`),
  },
  accept("eve", "to-team"),
  invite("ann", "team", "eve@elsewhere.example"),
  invite("ann", "team", "eve@B.example"),
  accept("ivy", "to-team-2"),
  {
    ...accept("ivy", "to-team-2"),
    name: "from a domain that is allowed",
    before: policy(`"allowedDomains" = '{example.com}'`),
  },
  { ...accept("eve", "to-team"), before: policy(`"allowedDomains" = '{}'`) },
  accept("fay", "to-home"),
  {
    ...accept("fay", "to-paused"),
    before: sql(`UPDATE "spaces" SET "pausedAt" = NULL WHERE "id" = $1`, "paused"),
  },
  people("ann", "team"),
  {
    ...invite("ann", "team"),
    name: "too many links",
    before: async (world) => {
      for (let index = 0; index < 20; index += 1) await link(world, `more-${index}`, "team");
    },
  },
  cancel("bob", "team"),
  cancel("ann", "team"),
  preview("fay", "more-1"),
  {
    ...invite("ann", "team"),
    name: "an owner who is a guest already",
    before: sql(`UPDATE "member" SET "role" = 'guest' WHERE "id" = $1`, "org-ann"),
  },
  people("ann", "team"),
  add("ann", "team", "gone"),
  create("ann", "As a guest"),

  {
    ...overrides("ann"),
    before: sql(`UPDATE "member" SET "role" = 'owner' WHERE "id" = $1`, "org-ann"),
  },
  ...["credentials", "voice", "models", "confirmations", "models"].map((setting) =>
    set("ann", setting, true),
  ),
  overrides("ann"),
  { ...overrides("ann"), crossed: true },
  overrides("bob"),
  set("bob", "voice", true),
  ...["voice", "models", "confirmations", "credentials", "credentials"].map((setting) =>
    set("ann", setting, false),
  ),
  set("ann", "confirmations", true),
  set("ann", "voice", true),
  set("ann", "else", true),

  join("ann", "new@example.com"),
  join("ann", "NEW@example.com"),
  join("ann", "of:bob"),
  join("ann", "of:gone"),
  {
    ...join("ann", "of:bob"),
    name: "an address like a member's",
    input: (world) => ({
      organizationId: world.id("org"),
      email: `${world.id("bob").replace("-", "_")}@example.com`,
    }),
  },
  join("bob", "x@example.com"),
  join("cat", "x@example.com"),
  joinMany("ann", ["a@example.com", "bob", "A@example.com", "b@example.com"]),
  joinMany("ann", ["bob"]),
  joinMany("bob", ["a@example.com", "b@example.com"]),
  {
    ...joinMany("ann", ["c@example.com", "c@b.example"]),
    before: policy(`"allowedDomains" = '{b.example}'`),
  },
  {
    ...join("ann", "late@b.example"),
    name: "too many invitations",
    before: async (world) => {
      for (let index = 0; index < 50; index += 1)
        await world.insert("invitation", {
          id: world.id(`more-${index}`),
          organizationId: world.id("org"),
          email: `more-${index}@b.example`,
          status: "pending",
          expiresAt: new Date(NOW + DAY),
          inviterId: world.id("ann"),
        });
    },
  },
  joinMany("ann", ["d@b.example", "more-1@b.example"]),
];

export const tables = [
  "spaces",
  "member",
  "space_members",
  "space_invites",
  "space_setting_overrides",
  "space_voice_preferences",
  "space_model_role_choices",
  "action_approval_rules",
  "action_auto_review_preferences",
  "vault_credentials",
  "invitation",
  "audit_events",
  "security_events",
  "memory_documents",
  "notification_preferences",
];
