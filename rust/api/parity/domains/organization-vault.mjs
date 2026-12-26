// The sign-ins that an organization's admins share with chosen bots.
import { ago } from "../world.mjs";

export async function seed(world) {
  await world.person("adm");
  await world.organization("adm-own", { adm: "owner" });
  await world.space("adm-own", "adm-own", ["adm"], { isDefault: true });
  await world.insert("member", {
    ...{ id: world.id("org-adm"), organizationId: world.id("org"), userId: world.id("adm") },
    ...{ role: "member,admin", createdAt: ago(1) },
  });
  await world.session("adm", "adm", "org");
  await world.space("team", "org", ["ann", "bob"]);
  await world.bot("mine", "ann");
  await world.bot("bobs", "bob");
  await world.bot("teams", "bob", "team");
  await world.bot("gone", "ann", "home", { archivedAt: ago(1) });
  await world.bot("gone-too", "ann", "home", { archivedAt: ago(1) });
  await world.bot("theirs", "cat", "away");
  const login = async (name, organization, bots, extra = {}) => {
    const id = world.id(name);
    const organizationId = world.id(organization);
    const origin = "https://site.example";
    await world.insert("organization_logins", { id, organizationId, name, origin, ...extra });
    for (const bot of bots)
      await world.insert("organization_login_grants", { loginId: id, botId: world.id(bot) });
  };
  await login("signed-in", "org", ["mine", "gone", "teams"], {
    ...{ name: "Shop", sessionCipher: "v2:kept", sessionVersion: 4 },
  });
  await login("plain", "org", [], { name: "Bank" });
  await login("same", "org", ["bobs"], { name: "Bank" });
  await login("unwanted", "org", ["bobs"]);
  await login("theirs", "other", ["theirs"], { sessionCipher: "v2:theirs" });
}

const at = (call, as, input, { name = "", ...extra } = {}) => ({
  call: `organizations/vault/${call}`,
  name: `${call} ${as} ${name || JSON.stringify(input ?? "").slice(0, 110)}`,
  as,
  input: (world) => {
    const { loginId, botIds, expectedBotIds, ...rest } = input ?? {};
    const ids = (names) => names?.map?.((name) => (name ? world.id(name) : name)) ?? names;
    return (
      input && {
        ...rest,
        ...(loginId !== undefined && { loginId: world.saved[loginId] ?? world.id(loginId) }),
        ...(botIds && { botIds: ids(botIds) }),
        ...(expectedBotIds && { expectedBotIds: ids(expectedBotIds) }),
      }
    );
  },
  ...extra,
});
const everyone = (call, input) => [
  ...["bob", "adm", "cat", "ann"].map((as) => at(call, as, input)),
  at(call, "phone", input, { native: false }),
];
const NEW = { origin: "https://New.example/login?a", name: " New \u202e one ", botIds: ["mine"] };
const PAGE = {
  ...{ url: "https://site.example/login", usernameLabel: "User", username: "a" },
  ...{ passwordLabel: "Password", password: "secret", submitLabel: "Go", successHeading: "Hi" },
};

export const steps = [
  ...everyone("settings"),
  ...everyone("list"),
  ...["home", "away", "team"].map((space) =>
    at("list", "ann", undefined, {
      name: `in ${space}`,
      headers: (world) => ({ "x-rakazo-space-id": world.id(space) }),
    }),
  ),

  at("create", "bob", NEW),
  at("create", "ann", NEW, {
    save: (world, { id }) => Object.assign(world.saved, { made: id }),
  }),
  at("create", "adm", { ...NEW, name: "None", botIds: [] }),
  at("create", "ann", { ...NEW, name: "Many", botIds: ["teams", "mine", "bobs", "mine"] }),
  ...[["gone"], ["theirs"], ["mine", "nobody"], [""], Array(101).fill("mine"), undefined].map(
    (botIds) => at("create", "ann", { ...NEW, botIds }),
  ),
  ...["", " ", "a".repeat(101), 4].map((name) => at("create", "ann", { ...NEW, name })),
  ...[
    ...["", "nothing", "http://site.example", "https://site.example:8443", "ftp://site.example"],
    ...["https://a:b@site.example", " https://site.example ", "https://site.example:443/x"],
    ...["https://bücher.example", `https://${"a".repeat(2050)}.example`, "https://1.2.3"],
  ].map((origin) => at("create", "ann", { ...NEW, origin })),
  at("list", "ann", undefined, { name: "with the new" }),

  at("setAgents", "bob", { loginId: "signed-in", botIds: [] }),
  at("setAgents", "ann", { loginId: "signed-in", botIds: ["mine", "gone", "bobs"] }),
  at("setAgents", "ann", { loginId: "signed-in", botIds: ["gone"] }),
  at("setAgents", "ann", { loginId: "same", botIds: ["bobs", "gone"] }),
  at("setAgents", "ann", { loginId: "same", botIds: ["bobs", "theirs"] }),
  at("setAgents", "ann", { loginId: "same", botIds: ["bobs"], expectedBotIds: ["mine"] }),
  at("setAgents", "ann", { loginId: "same", botIds: ["mine"], expectedBotIds: [] }),
  at("setAgents", "ann", {
    ...{ loginId: "same", botIds: ["mine", "teams"], expectedBotIds: ["bobs", "bobs"] },
  }),
  at("setAgents", "adm", { loginId: "same", botIds: [], expectedBotIds: ["teams", "mine"] }),
  at("setAgents", "ann", { loginId: "same", botIds: [], expectedBotIds: [] }),
  at("setAgents", "ann", { loginId: "made", botIds: ["bobs"] }),
  at("setAgents", "ann", { loginId: "theirs", botIds: [] }),
  at("setAgents", "cat", { loginId: "signed-in", botIds: [] }),
  at("setAgents", "ann", { loginId: "nothing", botIds: ["nobody"] }),
  at("setAgents", "ann", { loginId: "", botIds: [] }),

  at("revokeSession", "bob", { loginId: "signed-in" }),
  at("revokeSession", "ann", { loginId: "signed-in" }),
  at("revokeSession", "adm", { loginId: "signed-in" }, { name: "again" }),
  at("revokeSession", "ann", { loginId: "theirs" }),
  at("revokeSession", "ann", { loginId: "nothing" }),

  at("signIn", "bob", { ...PAGE, loginId: "plain" }),
  at("signIn", "ann", { ...PAGE, loginId: "plain" }),
  at("signIn", "ann", { ...PAGE, loginId: "plain", url: "https://elsewhere.example" }),
  at("signIn", "ann", { ...PAGE, loginId: "plain", url: "http://site.example" }),
  at("signIn", "ann", { ...PAGE, loginId: "plain", more: 1 }),
  at("signIn", "ann", { ...PAGE, loginId: "theirs" }),
  at("signIn", "ann", { ...PAGE, loginId: "nothing" }),

  at("remove", "bob", { loginId: "unwanted" }),
  at("remove", "adm", { loginId: "unwanted" }),
  at("remove", "ann", { loginId: "unwanted" }, { name: "again" }),
  at("remove", "ann", { loginId: "theirs" }),
  at("remove", "ann", { loginId: "" }),
  ...everyone("settings").map((step) => ({ ...step, name: `${step.name} at the end` })),
];

export const tables = ["security_events"];
const rows = (table, order) =>
  `SELECT to_jsonb(one) AS row FROM "${table}" AS one JOIN "organization_logins" AS login
    ON login."id" = one.${order} WHERE login."organizationId" LIKE $1`;
export const queries = {
  organization_logins: rows("organization_logins", '"id"'),
  organization_login_grants: rows("organization_login_grants", '"loginId"'),
};
