import { ago, DAY, NOW } from "../world.mjs";
import { BOTS, sharedBots } from "./scratchpad.mjs";

const day = (days) => new Date(NOW + days * DAY).toISOString().slice(0, 10);
const LINES = Array.from({ length: 300 }, (_, i) => `Fact ${i} & <more> é (saved 2026-01-01)`);

export async function seed(world) {
  await sharedBots(world, "memory");
  let number = 0;
  const document = async (name, bot, content, extra = {}) => {
    const member = extra.memberUserId;
    const row = {
      id: world.id(`doc-${name}`),
      spaceId: world.id("home"),
      botId: bot && world.id(`memory-${bot}`),
      ...(!member && { userId: world.id("ann"), scope: bot ? "bot" : "user" }),
      path: "MEMORY.md",
      content,
      createdAt: ago(9),
      updatedAt: ago(9 - number++ / 10),
      ...extra,
    };
    await world.insert(member ? "member_memory_documents" : "memory_documents", row);
    await world.insert(member ? "member_memory_revisions" : "memory_revisions", {
      id: world.id(`rev-${name}`),
      documentId: row.id,
      revision: row.revision ?? 1,
      content,
    });
  };
  await document("space", null, "# Space\nEveryone knows (saved 2026-01-01)");
  await document("space-archive", null, "Gone", { path: "ARCHIVE.md" });
  await document("space-notes", null, "x & y <z>\n".repeat(3_000), { path: "notes & more.md" });
  await document("space-old", null, "Old", { path: "old.md" });
  await document("space-tie", null, "Old", { path: "Éold.md", updatedAt: ago(8) });
  await document("space-tie-2", null, "Old", { path: "eold.md", updatedAt: ago(8), revision: 2 });
  await document(
    "open",
    "open",
    `# Open\r\nLasts (saved 2026-01-01, ends ${day(2)})\nLate (saved 2026-01-01, ends ${day(-3)})\nBy hand`,
  );
  await document("open-long", "open", "é".repeat(40_000), { path: "long.md" });
  await document("use", "use", `# Use\n${LINES.join("\n")}\nLast by hand`);
  await document("private", "private", "z".repeat(15_800));
  await document("selected", "selected", `By hand\n${"w ".repeat(1_900)}`);
  await document("secret", "secret", "Secret");
  await document("bobs", "bobs", LINES.slice(0, 95).join("\n"));
  await document("archived", "archived", "Archived");
  await document("away", null, "Away", { spaceId: world.id("away"), userId: world.id("cat") });
  const own = (person, content, extra) =>
    document(`own-${person}`, "private", content, { memberUserId: world.id(person), ...extra });
  await own("bob", "Bob's own (saved 2026-01-01)", { path: "bob.md" });
  await document("lost", "archived", "Left", { memberUserId: world.id("bob"), path: "left.md" });
  await document("hidden", "hidden-from-bob", "Hidden", {
    memberUserId: world.id("bob"),
    botId: world.id("memory-secret"),
    path: "hidden.md",
  });
  const suggest = (name, bot, content, extra = {}) =>
    world.insert("memory_suggestions", {
      id: world.id(`idea-${name}`),
      spaceId: world.id("home"),
      botId: world.id(`memory-${bot}`),
      proposerUserId: world.id("bob"),
      content,
      createdAt: ago(3 - number++ / 100),
      updatedAt: ago(3),
      ...extra,
    });
  await suggest("one", "private", "Ships on Fridays");
  await suggest("two", "private", "Ann's idea", { proposerUserId: world.id("ann") });
  await suggest("reject", "private", "No");
  await suggest("long", "private", "y".repeat(400));
  await suggest("done", "private", "Done", { status: "approved" });
  await suggest("open", "open", " By   hand ");
  await suggest("bobs", "bobs", "Fact 3 & <more> é");
  await suggest("new", "secret", "First\nSecond");
  await suggest("away", "away", "Away", { spaceId: world.id("away") });
}

const PEOPLE = ["ann", "bob"];
// The queries behind these name no order, so the database gives the rows in any.
const UNORDERED = ["list", "exportMarkdown"];
const at = (call, bot, as, input = {}, extra = {}) => ({
  unordered: UNORDERED.includes(call) && input.scope !== "member",
  call: `memory/${call}`,
  name: `${call} ${bot} ${as} ${JSON.stringify(input)}${extra.crossed ? " crossed" : ""}`,
  as,
  input: (world) => ({ ...input, ...(bot && { botId: world.id(`memory-${bot}`) }) }),
  ...extra,
});
const document = (call, name, as, input = {}) => ({
  call: `memory/${call}`,
  name: `${call} ${name} ${as} ${JSON.stringify(input).slice(0, 80)}`,
  as,
  input: (world) => ({ ...input, documentId: world.id(`doc-${name}`) }),
});
const update = (name, as, content, expectedRevision) =>
  document("update", name, as, { content, expectedRevision });
const review = (name, as, decision, content) => ({
  call: "memory/reviewSuggestion",
  name: `review ${name} ${as} ${decision} ${content ?? ""}`.slice(0, 80),
  as,
  input: (world) => ({ suggestionId: world.id(`idea-${name}`), decision, content }),
});
const DOCUMENTS =
  "space open use private selected secret bobs archived own-bob lost hidden away missing".split(
    " ",
  );

export const steps = [
  ...PEOPLE.flatMap((as) => [
    at("list", null, as),
    at("list", null, as, { scope: "user" }),
    at("list", null, as, { scope: "bot" }),
    at("list", null, as, { scope: "member" }),
    at("exportMarkdown", null, as),
  ]),
  ...BOTS.flatMap((bot) =>
    PEOPLE.flatMap((as) => [
      at("list", bot, as),
      at("budget", bot, as),
      at("list", bot, as, { scope: "member" }),
      at("list", bot, as, { scope: "member" }),
      at("suggestions", bot, as),
      at("exportMarkdown", bot, as),
    ]),
  ),
  at("budget", "private", "bob"),
  ...DOCUMENTS.flatMap((name) => PEOPLE.map((as) => update(name, as, `By ${as} \u202e`))),
  update("space", "ann", "One\0 more", 3),
  update("space", "ann", "One more", 3),
  update("space", "ann", "One more", 0),
  update("space", "ann", "", 4),
  at("list", null, "ann", {}, { crossed: true }),
  at("list", "private", "bob", { scope: "member" }, { crossed: true }),
  review("one", "bob", "approve"),
  review("two", "ann", "approve"),
  review("one", "ann", "approve"),
  review("one", "ann", "approve"),
  review("reject", "ann", "reject", "Edited"),
  review("done", "ann", "reject"),
  update("private", "ann", `${"z".repeat(15_700)}\n`),
  review("long", "ann", "approve"),
  review("long", "ann", "approve", "  Short &lt;fact&gt; (saved 2025-01-01)  "),
  review("open", "ann", "approve"),
  review("bobs", "bob", "approve"),
  review("new", "ann", "approve"),
  review("away", "ann", "approve"),
  review("missing", "ann", "approve"),
  ...["private", "open", "bobs"].flatMap((bot) =>
    PEOPLE.flatMap((as) => [at("list", bot, as), at("suggestions", bot, as)]),
  ),
  at("list", "private", "ann", {}, { crossed: true }),
  ...["space-notes", "open-long", ...DOCUMENTS].flatMap((name) =>
    ["bob", "ann"].map((as) => document("remove", name, as)),
  ),
  at("list", null, "ann"),
];
export const tables = [
  "memory_documents",
  "member_memory_documents",
  "memory_suggestions",
  "threads",
];
