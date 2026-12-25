// Skills that members and organizations keep, their files, and the routines that use them.
import { ago } from "../world.mjs";

const file = (name, description, more = "", body = "\nDo it.\n") =>
  `---\nname: ${name}\ndescription: ${description}\n${more}---\n${body}`;

export async function seed(world) {
  await world.person("cook");
  await world.person("admin");
  await world.person("plain");
  await world.person("visitor");
  await world.organization("guild", {
    cook: "member",
    admin: "admin",
    plain: "member",
    visitor: "guest",
  });
  await world.space("hall", "guild", ["cook", "admin", "plain", "visitor"], { isDefault: true });
  await world.space("shed", "guild", ["cook", "admin"], { name: "Shed" });
  for (const person of ["cook", "admin", "plain", "visitor"])
    await world.session(person, person, "guild");
  let made = 0;
  const skill = (name, extra = {}, person = "cook", space = "hall") =>
    world.insert("agent_skills", {
      id: world.id(`skill-${name}`),
      name,
      description: `About ${name}`,
      content: file(name, `About ${name}`),
      spaceId: person && world.id(space),
      userId: person && world.id(person),
      allSpaces: Boolean(person),
      createdAt: ago(50 - ++made),
      updatedAt: ago(20),
      ...extra,
    });
  const shared = (name, extra = {}) =>
    skill(name, { organizationId: world.id("guild"), ...extra }, null);

  await skill("Daily", {
    content: file(
      "Daily",
      "Use when: asked",
      "tags: [a, &x {b: 1}]\nother: *x\n10: ten\nZeta: 1\nalpha: |\n  text\n  more\n",
    ),
  });
  await skill("Daily standup");
  await skill("Local", { allSpaces: false });
  await skill("Remote", { allSpaces: false }, "cook", "shed");
  await skill("Reaching", { allSpaces: false }, "cook", "shed");
  await world.insert("agent_skill_spaces", {
    skillId: world.id("skill-Reaching"),
    spaceId: world.id("hall"),
    userId: world.id("cook"),
  });
  await skill("grill me ", { content: file("grill me", "Mine") });
  await skill("Broken", { content: "no frontmatter" });
  await skill("Unreadable", { content: file("Unreadable", "x", "a: [1\n") });
  await skill("Files", { files: { "a.md": "One", "b/c.md": "Two" } });
  await skill("Full", {
    files: Object.fromEntries(Array.from({ length: 40 }, (_, at) => [`${at}.md`, "x"])),
  });
  await skill("Heavy", {
    files: Object.fromEntries(
      Array.from({ length: 4 }, (_, at) => [`${at}.md`, "é".repeat(49_999)]),
    ),
  });
  await skill("Odd files", { files: { a: 1 } });
  await skill("Listed files", { files: JSON.stringify(["a"]) });
  await skill("From nowhere", { source: "market" });
  await skill("Gone soon");
  await skill("Admins", {}, "admin");
  await skill("Plains", {}, "plain");
  await skill("Visitors", {}, "visitor");
  await world.insert("capability_installs", {
    id: world.id("plugin"),
    name: "plugin",
    spaceId: world.id("hall"),
    userId: world.id("cook"),
    allSpaces: true,
    kind: "plugin",
    source: "plugin",
  });
  await skill("Plugged", { source: "plugin", installId: world.id("plugin") });
  await shared("Shared");
  await shared("Rules", { files: { "a.md": "One" } });
  await shared("Shared plugin", { source: "plugin" });

  await world.bot("chef", "cook", "hall");
  await world.bot("shed-chef", "cook", "shed");
  await world.bot("mine", "admin", "hall");
  const routine = (name, prompt, bot = "chef", person = "cook", space = "hall") =>
    world.insert("routines", {
      id: world.id(`routine-${name}`),
      spaceId: world.id(space),
      botId: world.id(bot),
      userId: world.id(person),
      name,
      prompt,
      crons: ["0 9 * * *"],
      createdAt: ago(9),
      updatedAt: ago(8),
    });
  await routine("daily", "Run @daily, then @Daily standup and @DAILY。x@Daily @Dailyx");
  await routine("shed", "@Daily", "shed-chef", "cook", "shed");
  await routine("text", "Say daily");
  await routine("admins", "@Daily @Shared @Rules", "mine", "admin");
  await routine("shared", "Use @Shared\n@shared", "shed-chef", "cook", "shed");
  await routine("local", "@Local", "chef");
  await routine("local-shed", "@Local", "shed-chef", "cook", "shed");
  await routine("both", "@Files x", "chef");
}

const call = (path, input, extra = {}) => ({
  call: `agentSkills/${path}`,
  name: `agentSkills/${path} ${extra.as ?? ""} ${extra.in ?? ""} ${JSON.stringify(input)?.slice(0, 160)}`,
  as: "cook",
  input: (world) => {
    const given = { ...input };
    if (given.skillId && !given.skillId.includes(":")) given.skillId = world.id(given.skillId);
    return given;
  },
  ...extra,
  ...(extra.in && { headers: (world) => ({ "x-rakazo-space-id": world.id(extra.in) }) }),
});
const list = (extra) => ({ ...call("list", {}, extra), input: undefined });
const get = (id, extra) => call("get", { skillId: `skill-${id}` }, extra);
const named = (name, extra) => call("get", { name }, extra);
const make = (input, extra) => call("create", input, extra);
const change = (id, input, extra) => call("update", { skillId: `skill-${id}`, ...input }, extra);
const save = (id, path, content, extra) => change(id, { file: { path, content } }, extra);
const remove = (id, extra) =>
  call("remove", { skillId: id.includes(":") ? id : `skill-${id}` }, extra);
const personal = (allowed) => async (world) => {
  await world.owner.query('UPDATE "organization" SET "allowPersonalPlugins" = $2 WHERE id = $1', [
    world.id("guild"),
    allowed,
  ]);
};

export const steps = [
  list(),
  list({ in: "shed" }),
  list({ as: "admin" }),
  list({ as: "plain" }),
  list({ as: "visitor" }),
  { ...list(), name: "agentSkills/list without plugins", before: personal(false) },
  { ...get("Plugged"), name: "agentSkills/get without plugins" },
  { ...get("Shared plugin"), before: personal(true) },
  get("Daily"),
  get("Plugged"),
  get("Shared"),
  get("Shared", { as: "admin" }),
  get("Shared", { as: "visitor" }),
  get("Remote"),
  get("Remote", { in: "shed" }),
  get("Reaching"),
  get("Local", { in: "shed" }),
  get("Admins"),
  get("From nowhere"),
  get("missing"),
  call("get", { skillId: "builtin:Rakazo" }),
  call("get", { skillId: "builtin:rakazo" }),
  call("get", { skillId: "builtin:Grill Me" }),
  call("get", {}),
  named(" daily STANDUP "),
  named("rakazo"),
  named("Grill me"),
  named("nothing"),
  named("  "),
  named("shared"),

  make({ content: file("Fresh", "New: one", "b: 2\na: [x, {y: z}]\n") }),
  make({ content: file("fresh", "Again") }),
  make({ content: file("rakazo", "Taken") }),
  make({ content: file("Grill Me", "Taken by one's own") }),
  make({ content: file("Remote", "Taken elsewhere") }),
  make({ content: file("Shared", "Own by that name") }),
  make({ content: "no" }),
  make({ content: "---\nname: x\n---\n" }),
  make({ content: "---\na: [\n---\n" }),
  make({ content: '---\nname: C:\\dir\ndescription: Use when: "x"\n\tb: 1\n---\n' }),
  make({ content: "---\nname: Quotes\ndescription: \"a \\d b\"\nmore: 'it''s'\n---" }),
  make({ content: "---\nname: null\ndescription: null\n---\n\n\nBody" }),
  make({ content: " ", name: "Parts", description: " Of it ", body: "\nDo\n" }),
  make({ content: " ", name: " ", description: "x" }),
  make({ name: "No body", description: "Here\u0000 and\u202e there" }),
  make({ name: "Turned\u202e", description: "x" }),
  make({ name: "Multi\nline", description: "a: b # c\n  d\n" }),
  make({ name: "é".repeat(80), description: "d".repeat(2000), body: "b".repeat(97_900) }),
  make({ name: "Too long", description: "d".repeat(2000), body: "b".repeat(98_500) }),
  make({ name: "n".repeat(81), description: "x" }),
  make({ content: "x".repeat(100_001) }),
  make({}),
  make({ name: "Ours", description: "x", organization: true }),
  make({ name: "Ours", description: "x", organization: true }, { as: "admin" }),
  make({ name: "ours", description: "x", organization: true }, { as: "admin" }),
  make({ name: "Grill Me", description: "x", organization: true }, { as: "admin" }),
  make({ name: "Ours", description: "x", organization: true }, { as: "visitor" }),
  make({ name: "Guests", description: "x" }, { as: "visitor" }),

  change("Daily", { description: "Changed" }),
  change("Daily", { body: "New body" }),
  change("Daily", { name: "Weekly" }),
  change("Daily", { name: "Daily standup" }),
  change("Daily", { name: "weekly" }),
  change("Daily", { name: "Weekly standup", content: " " }),
  change("Daily", { name: "Rakazo" }),
  change("Daily", { content: file("Weekly", "Whole") }),
  change("Local", { name: "Here" }),
  change("Files", { name: "Papers" }),
  change("Daily standup", { name: "Weekly x" }),
  change("grill me ", { description: "Own" }),
  change("grill me ", { name: "Grill Me" }),
  change("Broken", { description: "x" }),
  change("Broken", { content: file("Mended", "x") }),
  change("Unreadable", { name: "y" }),
  change("From nowhere", { description: "x" }),
  change("Plugged", { description: "x" }),
  change("Shared plugin", { description: "x" }, { as: "admin" }),
  change("Shared", { description: "x" }),
  change("Shared", { name: "Common" }, { as: "admin" }),
  change("Shared", { name: "Rules" }, { as: "admin" }),
  change("Shared", { name: "Rules" }, { as: "visitor" }),
  change("Admins", { name: "Rules" }, { as: "admin" }),
  change("Remote", { description: "x" }),
  change("Remote", { name: "Nearer" }, { in: "shed" }),
  change("missing", { description: "x" }),
  change("Daily", {}),
  change("Daily", { name: "" }),
  call("update", { skillId: "builtin:Rakazo", name: "x" }),

  save("Files", "a.md", "One"),
  save("Files", "a.md", "Other"),
  save("Files", "d.md", "Three\ttabs\n"),
  save("Files", "constructor", "x"),
  save("Files", "__proto__", "x"),
  save("Files", "SKILL.md", "x"),
  save("Files", "../x", "x"),
  save("Files", "a//b", "x"),
  save("Files", " a", "x"),
  save("Files", "a:b", "x"),
  save("Files", "a\u0007", "x"),
  save("Files", "", "x"),
  save("Files", "p".repeat(241), "x"),
  save("Files", "e.md", "bell\u0007"),
  save("Files", "e.md", "é".repeat(50_001)),
  save("Files", "e.md", "x".repeat(100_001)),
  save("Full", "0.md", "y"),
  save("Full", "more.md", "y"),
  save("Heavy", "more.md", "y".repeat(9)),
  save("Heavy", "0.md", "y"),
  save("Heavy", "more.md", "yes"),
  save("Odd files", "a", "x"),
  save("Listed files", "a", "x"),
  save("Local", "a", "x"),
  save("Local", "a", "x", { in: "shed" }),
  save("Plugged", "a", "x"),
  save("Rules", "a.md", "x"),
  save("Rules", "a.md", "x", { as: "admin" }),
  save("Rules", "a.md", "x", { as: "visitor" }),
  save("Shared plugin", "a.md", "x", { as: "admin" }),
  save("Admins", "a.md", "x"),
  change("Files", { file: { path: "a.md", content: "x" }, name: "y" }),
  make({ name: "Plan x", description: "Taken by a routine's words" }),
  change("Files", { name: "Plan" }),
  change("Files", { file: { path: "a.md", content: "x", more: 1 } }),
  change("Files", { file: {} }),
  change("Files", { file: null }),

  remove("Gone soon"),
  remove("Gone soon"),
  remove("Plugged"),
  remove("Admins"),
  remove("Rules"),
  remove("Rules", { as: "admin" }),
  remove("Remote"),
  remove("builtin:Rakazo"),
  remove("builtin:Rakazo"),
  remove("builtin:none"),
  call("get", { skillId: "builtin:Rakazo" }),
  named("Rakazo"),
  { ...list(), name: "agentSkills/list with one hidden" },
  { ...make({ name: "Rakazo", description: "Mine now" }), name: "agentSkills/create a hidden one" },
  change("Daily", { name: "Grill Me too" }),
  { ...list({ as: "admin" }), name: "agentSkills/list at the end" },
];

export const tables = ["agent_skills", "agent_skill_spaces", "routines"];
export const queries = {
  hidden: `SELECT jsonb_build_object('id', "id", 'hidden', "hiddenBuiltinSkills") AS row FROM "user" WHERE "id" LIKE $1`,
};
