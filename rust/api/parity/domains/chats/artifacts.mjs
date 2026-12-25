import { createHash } from "node:crypto";
import { mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { ago, NOW } from "../../world.mjs";

const TEXT = "Ünïcode — a file 📎";
const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk", "base64");
/** Longer than one piece of a sealed file, and not a whole number of them. */
const LONG = Buffer.from("0123456789abcdef-".repeat(12_345));
const MIB = 1024 * 1024;
const OFFICE = "application/vnd.openxmlformats-officedocument";

const SAID = "[0:00] Ann: Hello — all\n[1:01] Bob: Hi\n[61:01] Cat: ";

const id = (world, name) => world.id(`files-${name}`);
const folder = (world, space = "home") => join(world.data, "artifacts", world.id(space));
/** Ids on the disk are UUIDs; the last part tells the files of one world apart. */
const key = (world, name) => {
  const hash = createHash("sha256").update(id(world, name)).digest("hex");
  const part = (from, length) => hash.slice(from, from + length);
  return `${part(0, 8)}-${part(8, 4)}-4${part(12, 3)}-a${part(15, 3)}-${part(18, 12)}`;
};

export async function seed(world) {
  const bot = (name, person = "ann", extra = {}) =>
    world.bot(`files-${name}`, person, "home", extra);
  await bot("main");
  await world.thread("files-chat", "files-main");
  await bot("second");
  await world.thread("files-chat-second", "files-second");
  await bot("bobs", "bob");
  await world.thread("files-chat-bobs", "files-bobs", { userId: world.id("bob") });
  await bot("hidden", "bob", { access: "selected" });
  await world.insert("bot_members", {
    spaceId: world.id("home"),
    botId: id(world, "hidden"),
    userId: world.id("bob"),
    role: "editor",
  });
  await world.thread("files-chat-hidden", "files-hidden", { userId: world.id("bob") });
  await bot("usable", "ann", { spaceRole: "user" });
  await world.thread("files-chat-usable", "files-usable");
  await bot("old", "ann", { archivedAt: ago(1) });
  await world.thread("files-chat-old", "files-old");
  await bot("own", "ann", { conversationMode: "private" });
  await world.thread("files-chat-own", "files-own");
  await world.bot("files-away", "cat", "away");
  for (const person of ["ann", "bob"])
    await world.insert("threads", {
      id: id(world, `chat-own-${person}`),
      spaceId: world.id("home"),
      memberBotId: id(world, "own"),
      memberUserId: world.id(person),
      userId: world.id(person),
    });
  for (const [name, bots, extra] of [
    ["group", ["main", "second"], {}],
    ["closed", ["main", "old"], {}],
    ["put-away", ["main", "second"], { archivedAt: ago(1) }],
  ]) {
    await world.insert("chat_groups", {
      id: id(world, name),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      name: `The ${name}`,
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
        createdAt: new Date(NOW - 86_400_000 + index),
      });
  }
  await world.run("files-run", "files-main", "files-chat", "ann");

  let minute = 0;
  const file = async (name, bot, extra = {}, bytes = Buffer.from(`${TEXT} ${name}`)) => {
    const { space = "home", ...row } = extra;
    minute += 1;
    await world.insert("artifacts", {
      id: id(world, name),
      spaceId: world.id(space),
      userId: world.id("ann"),
      botId: bot && id(world, bot),
      name: `${name}.txt`,
      mimeType: "text/plain",
      size: bytes?.length ?? 5,
      hash: createHash("sha256").update(id(world, name)).digest("hex"),
      storageKey: key(world, name),
      createdAt: new Date(NOW - 7_200_000 + minute * 60_000),
      ...row,
    });
    if (!bytes || row.storageKey) return;
    mkdirSync(folder(world, space), { recursive: true });
    writeFileSync(join(folder(world, space), key(world, name)), bytes);
  };
  await file("plain", "main", { description: "Notes  about — it", runId: id(world, "run") });
  await file("long", "main", {}, LONG);
  await file("picture", "main", { name: "a.png", mimeType: "image/png", hash: "" }, PNG);
  await file("empty", "main", {}, Buffer.alloc(0));
  await file("gone", "main", {}, null);
  await file("elsewhere", "main", { storageKey: "../../secret" });
  await file("remote", "main", { storageKey: "object:0cb8f3f6-40b5-4b18-8a34-15bbf8a43b48" });
  await file("quoted", "main", { hash: 'a"b,c' });
  await file("shot", "main", { mimeType: "image/png;profile=step-screenshot" }, PNG);
  await file("page", "main", { mimeType: "text/html;profile=mcp-app" });
  await file("in-group", "main", { groupId: id(world, "group") });
  await file("no-bot", null);
  await file("bobs-file", "bobs", { userId: world.id("bob") });
  await file("hidden-file", "hidden", { userId: world.id("bob") });
  await file("own-ann", "own", { memberUserId: world.id("ann") });
  await file("own-bob", "own", { memberUserId: world.id("bob"), userId: world.id("bob") });
  await file("own-shared", "own");
  await file("away-file", "away", { space: "away", userId: world.id("cat") });
  await file("fixed", "usable");
  await file("mail", "main", { name: "mail.txt", standalone: true });
  // A family whose middle version is hidden from lists, and one that ends in a file of its own.
  for (const [version, extra] of [
    [1, {}],
    [2, { mimeType: "text/html;profile=mcp-app" }],
    [3, { runId: id(world, "run") }],
  ])
    await file(`story-${version}`, "main", {
      name: "Story.txt",
      version,
      rootArtifactId: version > 1 ? id(world, "story-1") : null,
      ...extra,
    });
  for (const version of [1, 2])
    await file(`draft-${version}`, "bobs", {
      name: "Draft.txt",
      version,
      rootArtifactId: version > 1 ? id(world, "draft-1") : null,
      userId: world.id("bob"),
    });

  const turns = [
    { speaker: "Ann", text: "Hello — all", startMs: 0, endMs: 900 },
    { speaker: "Bob", text: "Hi", startMs: 61_999, endMs: 62_500 },
    { speaker: "Cat", text: "", startMs: 3_661_000, endMs: 3_661_001 },
  ];
  for (const [name, transcript, extra] of [
    ["said", JSON.stringify(turns), {}],
    ["silent", "[]", {}],
    ["unshared", JSON.stringify(turns), { shareTranscript: false }],
    ["unready", JSON.stringify(turns), { status: "processing" }],
    ["deleted", null, {}],
    ["garbled", '[{"speaker":1}]', {}],
    ["broken", "[{", {}],
  ]) {
    await world.insert("meeting_sessions", {
      id: id(world, `meeting-${name}`),
      spaceId: world.id("home"),
      botId: id(world, "main"),
      userId: world.id("ann"),
      provider: "scripted",
      platform: "meet",
      status: "ready",
      shareTranscript: true,
      transcript,
      expiresAt: ago(-9),
      ...extra,
    });
    await file(`meeting-${name}`, "main", {
      size: name === "said" ? Buffer.byteLength(SAID) : 0,
      storageKey: `meeting-transcript:${id(world, `meeting-${name}`)}`,
      meetingSessionId: id(world, `meeting-${name}`),
    });
  }
  world.seal([["meetingSession", "files-meeting-said", ["transcript"]]]);
}

const json = (value) => Buffer.from(value).toString("base64");
const named =
  (names, more = {}) =>
  (world) => ({
    ...Object.fromEntries(Object.entries(names).map(([field, name]) => [field, id(world, name)])),
    ...(typeof more === "function" ? more(world) : more),
  });

const create = (name, input, more = {}) => ({
  call: "artifacts/create",
  as: "ann",
  name: `create ${name}`,
  input: named({ botId: "main" }, input),
  ...more,
});
const note = { name: "Note.txt", mimeType: "text/plain", contentBase64: json(TEXT) };

const get = (file, more = {}) => ({
  call: "artifacts/get",
  as: "ann",
  name: `get ${file}`,
  input: named({ botId: "main", artifactId: file }),
  ...more,
});
const byId = (file, more = {}) => ({
  call: "artifacts/getById",
  as: "ann",
  name: `get by id ${file}`,
  input: named({ artifactId: file }),
  ...more,
});

const query = (parts) => {
  const query = new URLSearchParams();
  for (const [name, value] of Object.entries(parts))
    if (value !== undefined && value !== null) query.append(name, value);
  return String(query);
};
/** Sends a file as the plain body. */
const upload = (name, { file = "Note.txt", kind = "text/plain", to = "main", ...more } = {}) => {
  const { body = TEXT, parts = () => ({}), headers = {}, ...rest } = more;
  return {
    as: "ann",
    name: `upload ${name}`,
    body,
    headers: (world) => ({
      "content-type": "application/octet-stream",
      "x-rakazo-file-name": encodeURIComponent(file),
      ...(typeof headers === "function" ? headers(world) : headers),
    }),
    address: (world) =>
      `/api/artifacts?${query({ botId: to && id(world, to), mimeType: kind, ...parts(world) })}`,
    ...rest,
  };
};
const download = (file, { parts = () => ({}), ...more } = {}) => ({
  as: "ann",
  name: `download ${file}`,
  method: "GET",
  address: (world) => `/api/artifacts/${id(world, file)}?${query(parts(world))}`,
  ...more,
});
const keep = (name) => (world, file) => {
  world.saved[name] = file.id;
};
const saved = (name, more = {}) => ({
  as: "ann",
  name: `download saved ${name}`,
  method: "GET",
  address: (world) => `/api/artifacts/${world.saved[name]}`,
  ...more,
});
const pictures = { kind: "image/png", file: "Picked.png", body: PNG };

const lists = [
  { as: "ann", input: named({ botId: "main" }) },
  { as: "bob", input: named({ botId: "main" }) },
  { as: "ann", input: named({ botId: "own" }) },
  { as: "bob", input: named({ botId: "own" }) },
  { as: "ann", input: named({ botId: "hidden" }) },
  { as: "bob", input: named({ botId: "hidden" }) },
  { as: "ann", input: named({ botId: "old" }) },
  { as: "ann", input: named({ botId: "away" }) },
  { as: "ann", input: { botId: "" } },
].map((step) => ({ call: "artifacts/list", unordered: true, ...step }));

const page = (name, input, more = {}) => ({
  call: "artifacts/listSpace",
  as: "ann",
  name: `list ${name}`,
  input,
  ...more,
});
const cursor = (parts) => `v1.${Buffer.from(JSON.stringify(parts)).toString("base64url")}`;
const place = { createdAt: ago(1).toISOString(), id: "z", botId: null, asOf: ago(0).toISOString() };
const next = (world, answer) => {
  world.saved.cursor = answer.nextCursor;
};
const further = ({ saved }) => ({ limit: 4, cursor: saved.cursor });

export const steps = [
  ...lists,
  page("all", {}),
  page("bob's", {}, { as: "bob" }),
  page("away", {}, { headers: (world) => ({ "x-rakazo-space-id": world.id("away") }) }),
  page("one bot", named({ botId: "main" })),
  page("own bot", named({ botId: "own" }), { as: "bob" }),
  page("hidden bot", named({ botId: "hidden" })),
  page("made by bots", { madeByBots: true }),
  page("none", { limit: 0 }),
  page("too many", { limit: 61 }),
  page("the first four", { limit: 4 }, { save: next }),
  page("four more", further, { save: next }),
  page("four more, read by the other", further, { crossed: true }),
  page("with another's cursor", further, { as: "bob" }),
  page("a cursor of another list", (world) => ({ ...further(world), madeByBots: true })),
  page("a cursor of another bot", (world) => ({
    ...further(world),
    botId: id(world, "main"),
  })),
  ...[
    ["", "empty"],
    ["v2.abc", "of another version"],
    ["v1.!!!", "unreadable"],
    [`v1.${Buffer.from("null").toString("base64url")}`, "nothing"],
    [`v1.${Buffer.from("[]").toString("base64url")}`, "a list"],
    [cursor(place), "complete"],
    [cursor({ ...place, id: "" }), "without an id"],
    [cursor({ ...place, id: "a\u0000" }), "with a NUL"],
    [cursor({ ...place, botId: undefined }), "without a bot"],
    [cursor({ ...place, botId: 3 }), "with a number"],
    [cursor({ ...place, madeByBots: null }), "made by null"],
    [cursor({ ...place, madeByBots: "no" }), "made by a word"],
    [cursor({ ...place, asOf: "then" }), "without a moment"],
    [cursor({ ...place, createdAt: 5 }), "with a number for a moment"],
  ].map(([cursor, name]) => page(`cursor ${name}`, { cursor })),

  ...["story-1", "story-3", "draft-2", "shot", "page", "hidden-file", "own-bob", "missing"].map(
    (file) => ({
      call: "artifacts/listVersions",
      as: "ann",
      name: `versions of ${file}`,
      input: named({ familyId: file }),
    }),
  ),

  ...["plain", "long", "picture", "empty", "gone", "elsewhere", "quoted", "shot", "page"].map(
    (file) => get(file),
  ),
  get("in-group"),
  get("in-group", {
    name: "from its group",
    input: named({ groupId: "group", artifactId: "in-group" }),
  }),
  get("plain", { name: "from a group", input: named({ groupId: "group", artifactId: "plain" }) }),
  get("in-group", { name: "closed", input: named({ groupId: "closed", artifactId: "in-group" }) }),
  get("in-group", { name: "old", input: named({ groupId: "put-away", artifactId: "in-group" }) }),
  get("plain", { name: "wrong bot", input: named({ botId: "second", artifactId: "plain" }) }),
  get("plain", {
    name: "both",
    input: named({ botId: "main", groupId: "group", artifactId: "plain" }),
  }),
  get("plain", { name: "neither", input: named({ artifactId: "plain" }) }),
  get("plain", { name: "as bob", as: "bob" }),
  ...["said", "silent", "unshared", "unready", "deleted", "garbled", "broken"].map((name) =>
    get(`meeting-${name}`),
  ),
  ...[
    "plain",
    "in-group",
    "no-bot",
    "hidden-file",
    "own-ann",
    "own-bob",
    "away-file",
    "missing",
  ].flatMap((file) => [byId(file), byId(file, { as: "bob", name: `bob gets by id ${file}` })]),

  create("a note", { ...note, clientNonce: "first" }, { save: keep("note") }),
  create("a note again", { ...note, clientNonce: "first", name: "Else.txt" }),
  create("a note for another bot", named({ botId: "second" }, { ...note, clientNonce: "first" })),
  create(
    "a note for a group",
    {
      ...note,
      clientNonce: "first",
    },
    { input: named({ groupId: "group" }, { ...note, clientNonce: "first" }) },
  ),
  byIdSaved("note"),
  create("its next version", { ...note, name: "nOTE.TXT", contentBase64: json("second") }),
  create("a described file", { ...note, name: "Told.txt", description: "  What it is \u202e " }),
  create("an empty description", { ...note, name: "Untold.txt", description: "   " }),
  create("a directed name", { ...note, name: "a\u202etxt.exe" }),
  create("a directed name again", { ...note, name: "atxt.exe" }),
  create("an unshown chat", { ...note, expectedThreadId: "else" }),
  create("the shown chat", (world) => ({ ...note, expectedThreadId: id(world, "chat") })),
  create("for a group", null, { input: named({ groupId: "group" }, note) }),
  create("for a group in its chat", null, {
    input: named({ groupId: "group", expectedThreadId: "chat-group" }, note),
  }),
  create("for a closed group", null, { input: named({ groupId: "closed" }, note) }),
  create("for an old group", null, { input: named({ groupId: "put-away" }, note) }),
  create("for an old bot", null, { input: named({ botId: "old" }, note) }),
  create("for a hidden bot", null, { input: named({ botId: "hidden" }, note) }),
  create("for an own chat", null, {
    input: named({ botId: "own" }, { ...note, clientNonce: "own" }),
    save: keep("own"),
  }),
  create("for bob's own chat", null, { as: "bob", input: named({ botId: "own" }, note) }),
  create("for an own chat again", null, {
    input: named({ botId: "own" }, { ...note, clientNonce: "own" }),
  }),
  create("once the bot is shared", null, {
    before: (world) => mode(world, "shared"),
    input: named({ botId: "own" }, { ...note, clientNonce: "own" }),
  }),
  create("for what was an own chat", null, {
    input: named({ botId: "own", expectedThreadId: "chat-own-ann" }, note),
  }),
  create("in an own chat again", null, {
    before: (world) => mode(world, "private"),
    input: named({ botId: "own", expectedThreadId: "chat-own-ann" }, note),
  }),
  ...[
    ["a.zip", "application/octet-stream"],
    ["a.RAR", "nothing/known"],
    ["a.7z", "application/x-7z"],
    ["a", "application/x-zip-compressed"],
    ["a.mp3", "audio/mp3"],
    ["a.txt", "audio/x-wav"],
    ["a.m4a", "AUDIO/X-M4A"],
    ["a.zip", "text/plain"],
    ["a.exe", "application/octet-stream"],
    ["zip", ""],
    ["a.docm", `${OFFICE}.wordprocessingml.document`],
    ["a.DOCX", `${OFFICE}.wordprocessingml.document`],
    [".xlsm", `${OFFICE}.spreadsheetml.sheet`],
    [`${"é".repeat(249)}.pptm`, `${OFFICE}.presentationml.presentation`],
    ["a.txt", "text/plain; charset=utf-8"],
    ["a.png", "image/png;profile=step-screenshot"],
    ["a.html", "text/html"],
    ["a.heic", "image/heic"],
  ].map(([name, mimeType]) =>
    create(`${name.slice(0, 9)} as ${mimeType}`, { ...note, name, mimeType }),
  ),
  ...[
    "",
    "   ",
    "AA==",
    " AB== ",
    "AAA=",
    "A===",
    "====",
    "AA=A",
    "AAA",
    "AA-_",
    "AAAA\n",
    "AA A",
  ].map((contentBase64) =>
    create(`of ${JSON.stringify(contentBase64)}`, { ...note, contentBase64 }),
  ),
  create("too large", { ...note, contentBase64: "A".repeat(4 * Math.ceil((10 * MIB) / 3) + 4) }),
  create("a byte too large", { ...note, contentBase64: json(Buffer.alloc(10 * MIB + 1)) }),
  create("as large as allowed", {
    ...note,
    name: "Large.txt",
    contentBase64: json(Buffer.alloc(10 * MIB, "x")),
  }),
  create("a name that is too long", { ...note, name: "a".repeat(256) }),
  create("a NUL", { ...note, name: "a\u0000b" }),
  create("a nonce that is too long", { ...note, clientNonce: "a".repeat(201) }),

  upload("a file", { file: "Sent.txt", save: keep("sent") }),
  saved("sent"),
  saved("sent", { name: "read by the other", crossed: true }),
  upload("the next version", { file: "sent.TXT" }),
  upload("a long file", { file: "Long.txt", body: LONG, save: keep("long") }),
  saved("long"),
  saved("long", { name: "long, read by the other", crossed: true }),
  upload("in chunks", { file: "Chunks.txt", body: LONG, chunked: true }),
  upload("with a nonce", { file: "Once.txt", parts: () => ({ clientNonce: "sent-once" }) }),
  upload("with a nonce again", { file: "Twice.txt", parts: () => ({ clientNonce: "sent-once" }) }),
  upload("with a nonce for another bot", {
    to: "second",
    parts: () => ({ clientNonce: "sent-once" }),
  }),
  upload("nothing", { body: "" }),
  upload("nothing in chunks", { body: "", chunked: true }),
  upload("too much", { body: Buffer.alloc(10 * MIB + 1), headers: { "content-length": null } }),
  upload("too much in chunks", { body: Buffer.alloc(10 * MIB + 1), chunked: true }),
  upload("an unknown type", { file: "a.exe", kind: "application/x-msdownload" }),
  upload("a type told by its name", { file: "a.zip", kind: " application/octet-stream " }),
  upload("an Office file", { file: "Sheet.xlsm", kind: `${OFFICE}.spreadsheetml.sheet` }),
  upload("without a type", { kind: undefined, parts: () => ({ mimeType: " " }) }),
  upload("without a name", { file: " " }),
  upload("a name that is too long", { file: "ü".repeat(256) }),
  upload("a long name", { file: `${"ü".repeat(251)}.txt` }),
  upload("a name with a NUL", { file: "a\u0000" }),
  upload("a name that is not encoded", { headers: { "x-rakazo-file-name": "50%.txt" } }),
  upload("a plain name", { headers: { "x-rakazo-file-name": "Plain name.txt" } }),
  upload("without the header", { headers: { "x-rakazo-file-name": null } }),
  upload("a form", { headers: { "content-type": "text/plain" } }),
  upload("a type with a charset", {
    headers: { "content-type": "application/octet-stream; charset=utf-8" },
  }),
  upload("a NUL", { parts: () => ({ other: "\u0000" }) }),
  upload("a nonce that is too long", { parts: () => ({ clientNonce: "a".repeat(201) }) }),
  upload("to nobody", { to: null }),
  upload("to both", { parts: (world) => ({ groupId: id(world, "group") }) }),
  upload("to a group", { to: null, parts: (world) => ({ groupId: id(world, "group") }) }),
  upload("to a closed group", { to: null, parts: (world) => ({ groupId: id(world, "closed") }) }),
  upload("to a missing group", { to: null, parts: (world) => ({ groupId: id(world, "none") }) }),
  upload("to a hidden bot", { to: "hidden" }),
  upload("to a missing bot", { to: "none" }),
  upload("to an old bot", { to: "old" }),
  upload("to an unshown chat", { parts: () => ({ expectedThreadId: "else" }) }),
  upload("to an own chat", { to: "own", save: keep("private") }),
  saved("private", { as: "bob", name: "from another's own chat" }),
  upload("something picked", {
    ...pictures,
    to: "own",
    parts: (world) => ({ pointSource: 1, expectedThreadId: id(world, "chat-own-ann") }),
  }),
  upload("something picked again", {
    ...pictures,
    to: "own",
    parts: (world) => ({ pointSource: 1, expectedThreadId: id(world, "chat-own-ann") }),
  }),
  upload("something picked for a shared chat", {
    ...pictures,
    parts: (world) => ({ pointSource: 1, expectedThreadId: id(world, "chat") }),
  }),
  upload("something picked for no chat", {
    ...pictures,
    to: "own",
    parts: () => ({ pointSource: 1 }),
  }),
  upload("something picked for a group", {
    ...pictures,
    to: null,
    parts: (world) => ({ pointSource: 1, groupId: id(world, "group") }),
  }),
  upload("something picked that is no picture", { to: "own", parts: () => ({ pointSource: 1 }) }),
  upload("from another site", { headers: { origin: "https://evil.example" } }),
  upload("from this site", { headers: { origin: "https://app.example" }, file: "Site.txt" }),
  upload("signed out", { as: undefined }),
  upload("with an old session", { as: "expired", native: false }),
  upload("to a stopped Space", {
    headers: (world) => ({ "x-rakazo-space-id": world.id("paused") }),
  }),
  upload("as someone else", { headers: { "x-rakazo-expected-user-id": "else" } }),

  ...["plain", "long", "picture", "empty", "gone", "elsewhere", "quoted", "shot"].map((file) =>
    download(file),
  ),
  ...["page", "in-group", "no-bot", "bobs-file", "hidden-file", "own-ann", "own-bob", "none"].map(
    (file) => download(file),
  ),
  ...["said", "silent", "unshared", "garbled"].map((name) => download(`meeting-${name}`)),
  download("hidden-file", { as: "bob", name: "bob downloads hidden-file" }),
  download("plain", { name: "for its bot", parts: (world) => ({ botId: id(world, "main") }) }),
  download("plain", { name: "for another", parts: (world) => ({ botId: id(world, "second") }) }),
  download("in-group", { name: "for its bot", parts: (world) => ({ botId: id(world, "main") }) }),
  download("in-group", {
    name: "for its group",
    parts: (world) => ({ groupId: id(world, "group") }),
  }),
  download("in-group", {
    name: "for a closed group",
    parts: (world) => ({ groupId: id(world, "closed") }),
  }),
  download("plain", {
    name: "for both",
    parts: (world) => ({ botId: id(world, "main"), groupId: id(world, "group") }),
  }),
  download("plain", { name: "for empty names", parts: () => ({ botId: "", groupId: "" }) }),
  download("plain", { name: "with a NUL", parts: () => ({ x: "a\u0000" }) }),
  download("plain", { name: "a NUL", address: () => "/api/artifacts/a%00b" }),
  download("plain", { name: "a broken escape", address: () => "/api/artifacts/a%zzb" }),
  download("plain", { name: "a slash", address: () => "/api/artifacts/a%2Fb" }),
  download("plain", { name: "deeper", address: () => "/api/artifacts/a/b", native: false }),
  download("plain", { name: "the folder", address: () => "/api/artifacts", native: false }),
  download("plain", { name: "only its head", method: "HEAD", native: false }),
  ...[
    '"HASH"',
    'W/"HASH"',
    "*",
    " * ",
    '"a", W/"HASH" ,"b"',
    '"HASH',
    "HASH",
    '"HASHx"',
    '"a"x"HASH"',
  ].map((header) =>
    download("plain", {
      name: `known as ${header}`,
      headers: (world) => ({
        "if-none-match": header.replace(
          "HASH",
          createHash("sha256").update(id(world, "plain")).digest("hex"),
        ),
      }),
    }),
  ),
  download("quoted", { name: "a tag with a comma", headers: { "if-none-match": 'x,"a"b,c"' } }),
  download("picture", {
    name: "known by its id",
    headers: (world) => ({ "if-none-match": `"${id(world, "picture")}"` }),
  }),
  download("gone", {
    name: "gone and known",
    headers: { "if-none-match": "*" },
  }),
  ...[
    ["cross-site", undefined],
    ["same-site", undefined],
    [" Cross-Site ", undefined],
    ["same-origin", undefined],
    ["cross-site", "https://app.example"],
    ["same-origin", "https://evil.example"],
  ].map(([site, origin]) =>
    download("plain", {
      name: `from ${site} ${origin ?? ""}`,
      headers: { "sec-fetch-site": site, ...(origin && { origin }) },
    }),
  ),
  download("plain", {
    name: "by a token from elsewhere",
    as: undefined,
    headers: (world) => ({
      authorization: `Bearer ${world.token("ann")}`,
      "sec-fetch-site": "cross-site",
    }),
  }),
  download("plain", { name: "signed out", as: undefined }),
  download("plain", { name: "without a Space", as: "unpinned", native: false }),
  download("plain", {
    name: "from a stopped Space",
    headers: (world) => ({ "x-rakazo-space-id": world.id("paused") }),
  }),
  download("away-file", {
    name: "from another Space",
    headers: (world) => ({ "x-rakazo-space-id": world.id("away") }),
  }),

  ...["missing", "shot", "own-bob", "away-file", "bobs-file", "elsewhere"].map((file) =>
    remove(file),
  ),
  remove("remote"),
  remove("fixed", { name: "remove from another's bot", as: "bob" }),
  remove("draft-2", { name: "remove another's draft" }),
  remove("draft-2", { name: "remove the draft", as: "bob" }),
  remove("gone"),
  remove("story-3"),
  remove("meeting-said"),
  remove("no-bot"),
  remove("own-ann"),
  remove("page"),
  {
    call: "artifacts/removeMany",
    as: "bob",
    input: (world) => ({
      artifactIds: ["fixed", "bobs-file", "fixed", "missing", "own-bob", "hidden-file"].map(
        (file) => id(world, file),
      ),
    }),
  },
  { call: "artifacts/removeMany", as: "ann", name: "remove none", input: { artifactIds: [] } },
  {
    call: "artifacts/removeMany",
    as: "ann",
    name: "remove until one fails",
    input: (world) => ({
      artifactIds: ["plain", "elsewhere", "long"].map((file) => id(world, file)),
    }),
  },
  { ...page("what is left", { limit: 60 }) },
];

function byIdSaved(name) {
  return byId(name, { input: ({ saved }) => ({ artifactId: saved[name] }), name: `saved ${name}` });
}
function remove(file, more = {}) {
  return {
    call: "artifacts/remove",
    as: "ann",
    name: `remove ${file}`,
    input: named({ artifactId: file }),
    ...more,
  };
}
function mode(world, conversationMode) {
  return world.owner.query(`UPDATE "bots" SET "conversationMode" = $2 WHERE "id" = $1`, [
    id(world, "own"),
    conversationMode,
  ]);
}

export const tables = ["artifacts"];

/** What is left on the disk, by size: who may read it, and whether it is sealed. */
export function requests(world) {
  const files = ["home", "away"].flatMap((space) =>
    readdirSync(folder(world, space)).map((name) => {
      const path = join(folder(world, space), name);
      const { size, mode } = statSync(path);
      const sealed = readFileSync(path).subarray(0, 4).toString("latin1") === "RKZA";
      return [space, size, (mode & 0o777).toString(8), sealed];
    }),
  );
  return files.map((file) => JSON.stringify(file)).sort();
}
