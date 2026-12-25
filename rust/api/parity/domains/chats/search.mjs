import { EVERY, file, text } from "../../blocks.mjs";
import { ago, DAY, NOW } from "../../world.mjs";

const id = (world, name) => world.id(`search-${name}`);
const link = (url, around = ["see ", " there"]) => text(around.join(url));
const FILLER = "Nothing of note was said here, and it went on for a while. ";

/** Chats by name: the messages in them, oldest first, as [blocks, more]. */
const CHATS = {
  main: [
    [[text("The quick brown fox")], { role: "user", by: "ann" }],
    [[text(`${FILLER}${FILLER}The QUICK brown fox jumped. ${FILLER}${FILLER}`)]],
    [[text("a quick word"), text("another quick word"), text("and nothing")]],
    [[text('50% off_season \\ “quoted” "straight"\nnext\ttab')]],
    [[text("50 percent, offXseason")]],
    [[link("https://quick.example/path?q=1"), link("https://quick.example/path?q=1")]],
    [[link("https://quick.example/a_(b)", ["(", "). And http://slow.example/quick, too"])]],
    [[text("**https://bold.example/quick**, ‘https://single.example/quick’")]],
    [[{ kind: "delivery", text: "the quick delivery" }]],
    [[{ kind: "steps", steps: [{ label: "Took a quicksand look", count: 2 }] }]],
    [[text("no kind beside"), 5, { no: "quicksilver" }]],
    [{ kind: "text", text: "quick but no list" }],
    [[text("東京タワーに行きました")]],
    [[text("京都と大阪、東京")]],
    [[text("İstanbul’da İİİİ quick İİİİ kapı")]],
    [[text("ΟΔΥΣΣΕΥΣ και ΣΟΦΟΣ")]],
    [[text(`${"😀".repeat(70)} emoji ${"😀".repeat(70)}`)]],
    [[text("a x b")]],
  ],
  sealed: [
    [[text("Sealed foxglove, first of all")], { role: "user", by: "bob" }],
    [[text("foxes gather by the glove")]],
    [[link("https://sealed.example/foxglove/list")]],
    [[{ kind: "steps", steps: [{ label: "Pressed a foxglove flower", count: 1 }] }]],
    [[text("Sealed x marks a z")]],
    [[text("封印された東京の話")]],
    [[text("東の京")]],
    [[text("50% off_season sealed")]],
    [[{ kind: "delivery", text: "a foxglove delivery" }]],
    [[text("foxglove ".repeat(80))]],
  ],
  hidden: [[[text("quick secret of a hidden bot")]]],
  old: [[[text("quick words put away")]]],
  bobs: [[[text("quick words of a bot of bob")]]],
  own: [[[text("quick in the shared chat of a private bot")]]],
  "own-ann": [[[text("quick only for ann")]], [[link("https://ann.example/quick")]]],
  "own-bob": [[[text("quick only for bob")]]],
  group: [
    [[text("quick group talk")], { from: "main" }],
    [[link("https://group.example/quick")], { from: "second" }],
  ],
  closed: [[[text("quick talk in a closed group")], { from: "main" }]],
  "put-away": [[[text("quick talk in an archived group")], { from: "main" }]],
  nameless: [[[text("quick talk without a name")], { from: "main" }]],
};
/** Sealed with a later key of the Space. */
const NEWER = [[[text("a foxglove under a newer key")]], [[text("東京の新しい鍵")]], [[text("z")]]];
/** Every kind of block, sealed and as it is. */
const every = EVERY.map((blocks) => [blocks]);

async function chat(world, name, messages, since = NOW - DAY) {
  for (const [seq, [blocks, extra = {}]] of messages.entries()) {
    const { role = "bot", by, from, ...row } = extra;
    await world.insert("messages", {
      id: id(world, `${name}-${seq}`),
      threadId: id(world, `chat-${name}`),
      seq,
      role,
      blocks: JSON.stringify(blocks),
      createdAt: new Date(since + seq * 1000),
      ...(by ? { authorUserId: world.id(by) } : {}),
      ...(from ? { botId: id(world, from) } : {}),
      ...row,
    });
  }
}

export async function seed(world) {
  const bot = async (name, person = "ann", extra = {}, space = "home") => {
    await world.bot(`search-${name}`, person, space, { name: `Bot ${name}`, ...extra });
    if (space === "home")
      await world.thread(`search-chat-${name}`, `search-${name}`, { userId: world.id(person) });
  };
  await bot("main");
  await bot("second", "ann", { name: "Zephyr", description: "" });
  await bot("third", "ann", { name: "Other", description: "Knows about ZEPHYR winds" });
  await bot("opaque", "ann", { name: "3f2b8c1e-9a4d-4c6e-8b1f-2d7e5a9c0b13" });
  await bot("signs", "ann", { name: "  100%_done\\x  " });
  await bot("plainer", "ann", { name: "100 undone" });
  await bot("bobs", "bob", { name: "Zephyr of Bob" });
  await bot("hidden", "bob", { name: "Zephyr hidden", access: "selected" });
  await bot("old", "ann", { name: "Zephyr old", archivedAt: ago(1) });
  await bot("own", "ann", { conversationMode: "private" });
  await bot("sealed");
  await bot("newer");
  await bot("every");
  await bot("everysealed");
  await bot("paged");
  await bot("scanned");
  for (let index = 0; index < 8; index += 1)
    await bot(`many-${index}`, "ann", { name: `Crowded ${7 - index}` });
  await world.insert("bot_members", {
    spaceId: world.id("home"),
    botId: id(world, "hidden"),
    userId: world.id("bob"),
    role: "editor",
  });
  for (const person of ["ann", "bob"])
    await world.insert("threads", {
      id: id(world, `chat-own-${person}`),
      spaceId: world.id("home"),
      memberBotId: id(world, "own"),
      memberUserId: world.id(person),
      userId: world.id(person),
    });
  for (const [name, bots, extra] of [
    ["group", ["main", "second"], { name: "Zephyr crew" }],
    ["closed", ["main", "old"], { name: "Zephyr closed" }],
    ["put-away", ["main", "second"], { name: "Zephyr away", archivedAt: ago(1) }],
    ["nameless", ["main", "second"], { name: "" }],
    ...Array.from({ length: 7 }, (_, index) => [
      `crowd-${index}`,
      ["main", "second"],
      { name: `Crowded group ${6 - index}` },
    ]),
  ]) {
    await world.insert("chat_groups", {
      id: id(world, name),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      updatedAt: ago(1),
      ...extra,
    });
    await world.insert("threads", {
      id: id(world, `chat-${name}`),
      spaceId: world.id("home"),
      groupId: id(world, name),
      userId: world.id("ann"),
    });
    for (const [index, member] of bots.entries())
      await world.insert("chat_group_members", {
        id: id(world, `${name}-${member}`),
        groupId: id(world, name),
        botId: id(world, member),
        createdAt: new Date(NOW - DAY + index),
      });
  }
  for (const [name, messages] of Object.entries(CHATS)) await chat(world, name, messages);
  await chat(world, "every", every);
  await chat(world, "everysealed", every);
  // A Space where nothing was ever sealed.
  await world.bot("search-far", "cat", "away", { name: "Far" });
  await world.thread("search-chat-far", "search-far", {
    spaceId: world.id("away"),
    userId: world.id("cat"),
  });
  await chat(world, "far", [
    [[text("far foxglove x")]],
    [[link("https://far.example/foxglove")]],
    ...Array.from({ length: 30 }, (_, index) => [[text(`far crowd ${index}`)]]),
  ]);
  await files(world);
  await routines(world);
  await world.seal([
    ...CHATS.sealed.map((_, seq) => ["message", `search-sealed-${seq}`, ["blocks"]]),
    ...every.map((_, seq) => ["message", `search-everysealed-${seq}`, ["blocks"]]),
  ]);
  await crowds(world);
  await chat(world, "newer", NEWER, NOW - 60_000);
  await world.seal([
    ["newKey", "home"],
    ...NEWER.map((_, seq) => ["message", `search-newer-${seq}`, ["blocks"]]),
  ]);
}

/** Many messages with the words of one that is sealed, but not in the order asked for. */
async function crowds(world) {
  const copies = async (name, blocks, after, count) => {
    const messages = blocks.map((_, index) => `search-${name}-${index}`);
    await chat(
      world,
      name,
      blocks.map((one) => [one]),
    );
    await world.seal(messages.map((one) => ["message", one, ["blocks"]]));
    // Only the search index matters of a copy, so it may hold what the first one does in the open.
    await world.owner.query(
      `INSERT INTO "messages" ("id", "threadId", "seq", "role", "blocks", "createdAt", "searchTokens")
        SELECT $1 || '-copy-' || place, "threadId", 100 + place, 'bot', $4::jsonb, $2::timestamp + place * interval '1 second', "searchTokens"
        FROM "messages", generate_series(1, $3::int) AS place WHERE "id" = $1`,
      [
        world.id(messages[0]),
        new Date(NOW - DAY + after).toISOString().replace("Z", ""),
        count,
        JSON.stringify(blocks[0]),
      ],
    );
  };
  // The one that says it is on the third page.
  await copies("paged", [[text("lantern paper")], [text("a paper lantern at last")]], 60_000, 250);
  // It is past the newest that are read without an index.
  await copies("scanned", [[text("one ż")], [text("the ż ß one")]], 120_000, 210);
}

async function files(world) {
  let made = 0;
  const artifact = async (name, of, extra = {}, saidIn = of) => {
    made += 1;
    await world.insert("artifacts", {
      id: id(world, `file-${name}`),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      botId: of && id(world, of),
      name: `Ledger ${name}.txt`,
      mimeType: "text/plain",
      size: 100 + made,
      hash: `hash-${name}`,
      storageKey: `key-${name}`,
      createdAt: new Date(NOW - DAY + made * 1000),
      ...extra,
    });
    if (!saidIn) return;
    for (const [index, chatOf] of [saidIn].flat().entries())
      await world.insert("messages", {
        id: id(world, `with-${name}-${index}`),
        threadId: id(world, `chat-${chatOf}`),
        seq: 1000 + made * 10 + index,
        role: "bot",
        blocks: JSON.stringify([{ ...file(`${name}.txt`), artifactId: id(world, `file-${name}`) }]),
        createdAt: new Date(NOW - DAY + 100_000 + made * 1000 + index),
      });
  };
  await artifact("shared", "main");
  await artifact("twice", "main", {}, ["main", "main"]);
  await artifact("unsaid", "main", {}, null);
  await artifact("said-elsewhere", "main", {}, "second");
  await artifact("signs", "main", { name: "50%_off\\.csv" });
  await artifact("shot", "main", { mimeType: "image/png;profile=step-screenshot" });
  await artifact("newer", "main", { version: 2, rootArtifactId: id(world, "file-shared") });
  await artifact("bobs", "bobs", { userId: world.id("bob") });
  await artifact("hidden", "hidden", { userId: world.id("bob") });
  await artifact("old", "old");
  await artifact("own-ann", "own", { memberUserId: world.id("ann") }, "own-ann");
  await artifact("own-bob", "own", { memberUserId: world.id("bob") }, "own-bob");
  await artifact("own-shared", "own", {}, "own");
  await artifact("own-all", "own", {}, ["own-ann", "own-bob", "own"]);
  await artifact("group", "main", { groupId: id(world, "group") }, "group");
  await artifact("group-in-bot", "main", { groupId: id(world, "group") }, "main");
  await artifact("closed", "main", { groupId: id(world, "closed") }, "closed");
  await artifact("nobodys", null, {}, "main");
  for (let index = 0; index < 30; index += 1)
    await artifact(
      `stack-${index}`,
      "main",
      { name: `Stack ${29 - index}.pdf` },
      index % 3 ? "main" : null,
    );
}

async function routines(world) {
  let made = 0;
  const routine = (name, of, extra = {}, person = "ann") =>
    world.insert("routines", {
      id: id(world, `routine-${name}`),
      spaceId: world.id("home"),
      botId: id(world, of),
      userId: world.id(person),
      name: `Almanac ${name}`,
      prompt: "Say hello",
      crons: ["0 9 * * *"],
      createdAt: ago(100 - ++made),
      updatedAt: ago(1),
      ...extra,
    });
  await routine("plain", "main");
  await routine("asked", "main", {
    name: "Morning",
    prompt: `${FILLER}Read the ALMANAC before anything. ${FILLER}${FILLER}`,
  });
  await routine("signs", "main", { prompt: "save 50%_now\\then" });
  await routine("bobs", "bobs", {}, "bob");
  await routine("hidden", "hidden", {}, "bob");
  await routine("old", "old");
  await routine("own-ann", "own", { memberUserId: world.id("ann") });
  await routine("own-bob", "own", { memberUserId: world.id("bob") }, "bob");
  await routine("own-of-ann", "own");
  await routine("own-of-bob", "own", {}, "bob");
  await routine("group", "own", { threadId: id(world, "chat-group") }, "bob");
  for (let index = 0; index < 30; index += 1)
    await routine(`daily-${index}`, "main", { name: `Daily ${29 - index}` });
}

const search = (as, q, extra = {}) => ({
  name: `${as} searches ${`${JSON.stringify(q)}`.slice(0, 60)}`,
  call: "search/query",
  as,
  input: { q },
  ...extra,
});
const away = { headers: (world) => ({ "x-rakazo-space-id": world.id("away") }) };
const asked = [
  ...["quick", "QUICK  ", "\n quick brown", "quicksand", "quicksilver", "delivery", "nothing"],
  ...["zephyr", "Zephyr", "bot", "crowd", "crowded", "100%_done\\", "100%", "3f2b8c1e", "undone"],
  ...["ledger", "ledger s", "stack", "50%_", "50%", "off_season", "offXseason", "\\", "_", "%"],
  ...["almanac", "daily", "hello", "%_now\\", '"straight"', '"', "“quoted”", "next\ttab", "x"],
  ...["foxglove", "fox", "foxes", "Sealed foxglove", "glove by", "z", "sealed x", "marks a z"],
  ...[
    "東京",
    "京都",
    "東",
    "東の",
    "封印",
    "の話",
    "東京 話",
    "İ",
    "i̇i̇",
    "istanbul",
    "σοφος",
    "ΣΟΦΟΣ",
  ],
  ...["😀", "emoji", "https://", "sealed.example", "ann.example", "group.example", "/quick"],
  ...[
    "paper lantern",
    "lantern paper",
    "ż ß",
    "ß one",
    "kind",
    "text",
    "steps",
    "artifactId",
    "a",
    "e",
  ],
  ...["", "   ", "\u0000", "quick\u0000", "\ud83d", "a".repeat(200), "😀".repeat(100)],
  ...["search-", "ß", "ſealed", "K", "null", "true", "transcript", "indented", "First  choice"],
];

export const steps = [
  ...asked.flatMap((q) => [search("ann", q), search("bob", q)]),
  ...["foxglove", "x", "crowd", "far", "quick"].flatMap((q) => [
    search("cat", q, away),
    search("ann", q, away),
  ]),
  search("cat", "quick"),
  search("bob", "quick", away),
  search("ann", "a".repeat(201)),
  search("ann", 5),
  search("ann", undefined),
  search(undefined, "quick"),
  search("gone", "quick", { native: false }),
  { call: "search/query", as: "ann", input: { q: "quick", more: true } },
];
