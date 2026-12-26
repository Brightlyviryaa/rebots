// People who are taken out of an organization, and who has their Spaces from then on.
import {
  belongings,
  browser,
  queries as byBrowser,
  owns,
  tables as theirs,
} from "../../belongings.mjs";
import { text } from "../../blocks.mjs";
import { queries as byChat, tables as byOwner, chats, requests, run, said } from "../../chats.mjs";
import { queries as byComputer, computer } from "../../computers.mjs";
import { ago, DAY, NOW } from "../../world.mjs";

export { requests };
export const tables = [...theirs, ...byOwner, "bots", "invitation", "audit_events"];
export const queries = { ...byChat, ...byBrowser, ...byComputer };

const HANDED = { native: false };
/** Who is taken out, with what their account is called when it is not by this name. */
const PEOPLE = {
  plain: {},
  solo: { name: "  Solo Person " },
  nameless: { name: "" },
  opaque: { name: "clx3k9d8f0000qwertyuiopas" },
  long: { name: `${"long name ".repeat(5)}and then🎉🎉 even more` },
  turned: { name: "Turned \u202eround" },
  shares: {},
  "co-owns": {},
  "with-guest-owner": {},
  "of-guest-owner": {},
  "with-guests": {},
  known: {},
  knows: {},
  many: {},
  runs: {},
  "is-guest": {},
  "was-guest": {},
  invited: {},
  boss: {},
  second: {},
  wakes: {},
};
/** Spaces: the organization's people in them, owners first after how many there are. */
const SPACES = {
  "solo-1": [1, "solo"],
  "solo-2": [1, "solo"],
  "nameless-1": [1, "nameless"],
  "opaque-1": [1, "opaque"],
  "long-1": [1, "long"],
  "turned-1": [1, "turned"],
  // Whoever was there first of those who stay in the organization.
  "shares-1": [1, "shares", "gus", "nick", "mia"],
  "shares-2": [1, "shares", "olga"],
  "co-owns-1": [2, "mia", "co-owns", "nick"],
  "co-owns-2": [2, "co-owns", "nick", "mia"],
  "guest-1": [2, "gus", "with-guest-owner", "nick"],
  "guest-2": [2, "gus", "with-guest-owner"],
  "guest-3": [2, "gus", "mia", "of-guest-owner"],
  "guest-4": [1, "gus", "of-guest-owner", "nick"],
  "guests-1": [1, "with-guests", "gus"],
  "known-1": [1, "known", "olga"],
  "knows-1": [1, "knows", "adam"],
  "many-1": [1, "mia", "many"],
  "many-2": [1, "many"],
  "many-3": [1, "mia", "many"],
  "many-4": [1, "many", "nick"],
  "is-guest-1": [1, "mia", "is-guest"],
  "wakes-1": [1, "mia", "wakes", "nick"],
  "wakes-2": [1, "mia", "wakes", "nick"],
};
const WAITING = { messages: [said("mia", text("And this"))], runs: { run: run("running") } };
const wakes = ["wakes-1", "wakes-2"].map((space) =>
  chats({ space, owner: "wakes", all: { busy: WAITING } }),
);

export async function seed(world) {
  for (const person of ["olga", "adam", "mia", "nick", "gus", "zoe"]) await world.person(person);
  for (const [person, extra] of Object.entries(PEOPLE)) await world.person(person, extra);
  const everyone = Object.fromEntries(Object.keys(PEOPLE).map((person) => [person, "member"]));
  await world.organization("firm", {
    ...{ ...everyone, olga: "owner", adam: "admin", mia: "member", nick: "member", gus: "guest" },
    ...{ "is-guest": "guest", "was-guest": "guest", boss: "admin", second: "owner" },
  });
  await world.organization("zoes", { zoe: "owner" });
  await world.space("lobby", "firm", ["olga", "adam", "mia", "nick", "plain", "many"], {
    isDefault: true,
  });
  await owns(world, "lobby", "olga");
  await world.space("zoes-home", "zoes", ["zoe"], { isDefault: true });
  for (const [space, [owners, ...people]] of Object.entries(SPACES)) {
    await world.space(space, "firm", people);
    for (const person of people.slice(0, owners)) await owns(world, space, person);
  }
  for (const person of ["olga", "adam", "mia", "gus", "solo", "plain"])
    await world.session(person, person, "firm");
  await world.session("zoe", "zoe", "zoes");

  const invite = (name, by, email, extra = {}) =>
    world.insert("invitation", {
      ...{ id: world.id(`invitation-${name}`), organizationId: world.id("firm"), email },
      ...{ role: "member", status: "pending", expiresAt: new Date(NOW + DAY), createdAt: ago(1) },
      ...{ inviterId: world.id(by), ...extra },
    });
  const address = (person) => `${world.id(person)}@example.com`.toLowerCase();
  await invite("by-them", "invited", "a@example.com");
  await invite("by-them-used", "invited", "b@example.com", { status: "accepted" });
  await invite("to-them", "olga", address("invited"));
  await invite("to-them-refused", "olga", address("invited"), { status: "rejected" });
  await invite("to-them-in-capitals", "olga", `${world.id("invited")}@EXAMPLE.COM`);
  await invite("to-another", "olga", address("mia"));
  await invite("elsewhere", "invited", "c@example.com", { organizationId: world.id("zoes") });
  await world.owner.query(`UPDATE "user" SET "email" = upper("email") WHERE "id" = $1`, [
    world.id("invited"),
  ]);

  for (const space of ["shares-1", "many-1", "many-2"]) {
    const [, ...people] = SPACES[space];
    const person = space.slice(0, -2);
    await world.bot(`${space}-bot`, person, space);
    await world.thread(`${space}-chat`, `${space}-bot`, {
      ...{ spaceId: world.id(space), userId: world.id(person) },
    });
    for (const one of people) await belongings(world, space, one, `${space}-bot`);
    await browser(world, space, person, "laptop");
  }
  const sealed = [];
  for (const chat of wakes) {
    sealed.push(...(await chat.seed(world)));
    const id = chat.named("busy");
    await world.insert("steering_messages", {
      ...{ id: world.id(`${id}-waits`), messageId: world.id(`${id}-0`) },
      ...{ botId: world.id(id), userId: world.id("mia") },
    });
  }
  await world.owner.query(`UPDATE "spaces" SET "pausedAt" = $2 WHERE "id" = $1`, [
    world.id("wakes-2"),
    ago(1),
  ]);
  // The Team Computer of a Space that changes hands, and one that somebody still controls.
  const team = (space, person, extra = {}) =>
    computer(world, space, person, `${space}-${person}`, {
      ...{ scope: "team", scopeKey: `team:${world.id(space)}:${world.id(person)}`, ...extra },
    });
  await team("solo-1", "solo");
  await team("solo-2", "solo");
  await team("solo-2", "olga");
  await team("many-3", "mia", {
    ...{ controlHolder: "user", controlLeaseId: "lease", controlUserId: world.id("many") },
    controlLeaseExpiresAt: ago(-0.01),
  });
  world.seal(sealed);
}

const remove = (as, person, { of = "firm", name = "", ...extra } = {}) => ({
  call: "organizations/members/remove",
  name: `remove ${as} ${person} ${of} ${name}`,
  as,
  input: (world) => ({ organizationId: world.id(of), userId: world.id(person) }),
  ...extra,
});

export const steps = [
  remove("mia", "plain"),
  remove("gus", "plain"),
  remove("zoe", "plain"),
  remove("zoe", "plain", { of: "zoes" }),
  remove("olga", "plain", { of: "nowhere" }),
  remove("olga", "olga"),
  remove("adam", "olga"),
  remove("adam", "second"),
  remove("adam", "adam"),
  remove("adam", "zoe"),
  remove("adam", "nobody"),
  remove("adam", "plain"),
  remove("adam", "plain", { name: "again" }),
  { call: "spaces/list", as: "plain", native: false },

  remove("olga", "solo"),
  remove("olga", "nameless"),
  remove("olga", "opaque"),
  remove("olga", "long"),
  remove("olga", "turned"),
  remove("olga", "shares"),
  remove("olga", "co-owns"),
  remove("olga", "with-guest-owner"),
  remove("olga", "of-guest-owner"),
  remove("adam", "with-guests"),
  remove("olga", "known"),
  remove("adam", "knows"),
  remove("olga", "many", HANDED),
  remove("olga", "many", { name: "again" }),
  remove("olga", "is-guest"),
  remove("olga", "was-guest"),
  remove("olga", "invited"),
  remove("adam", "boss"),
  remove("olga", "wakes"),
  remove("olga", "runs"),
  {
    call: "organizations/members/list",
    as: "olga",
    input: (world) => ({ organizationId: world.id("firm") }),
  },
  { call: "spaces/list", as: "olga" },
];
