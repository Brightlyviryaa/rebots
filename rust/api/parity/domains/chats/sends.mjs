// What people send into chats, while the bots of those may be at work.
import { EVERY, file, text } from "../../blocks.mjs";
import { asking, atWork, bot, card, chats, run, said, waiting } from "../../chats.mjs";
import { ago, DAY, NOW } from "../../world.mjs";
import { choice, connect, key } from "../models/models.mjs";

export { queries, requests, tables } from "../../chats.mjs";

const SPACE = "sends";
const PEOPLE = ["sue", "sam", "sid", "sol"];
const HI = said("sue", text("Hi"));
const HELLO = bot(text("Hello **there**, you all"));
const FILES = {
  "notes.txt": {},
  "a.png": { mimeType: "image/png", size: 7 },
  "b.jpg": { mimeType: "image/jpeg" },
};
const screen = (person) => ({
  messages: [HI, bot(text("Yours"), { run: "run" })],
  runs: { run: run("waiting_takeover", { person }) },
});
const STATES = {
  ...atWork("sue", "sam"),
  ...asking("sue", "sam"),
  "takes the screen": screen("sue"),
  "takes the screen for sam": screen("sam"),
  "asks two": {
    messages: [HI, bot(card("One?"), { run: "run" }), bot(card("Two?"), { run: "other" })],
    runs: { run: run("waiting_input"), other: run("waiting_input", { trigger: "created" }) },
  },
  "asks and works": {
    messages: [HI, bot(card("One?"), { run: "run" })],
    runs: { run: run("waiting_input", { trigger: "routine" }), other: run("running") },
  },
};

const GROUP = ["ada", "bo", "cy"];
const inGroup = (runs = {}, messages = [], more = {}) => ({
  group: GROUP,
  messages: [HI, bot(text("I am Ada"), { of: "ada" }), ...messages],
  runs,
  ...more,
});
const asks = (of, name = "run", block = card("Which?")) => bot(block, { of, run: name });
const GROUP_STATES = {
  "all rest": inGroup(),
  "ada asks": inGroup({ run: run("waiting_input", { of: "ada" }) }, [asks("ada")]),
  "bo asks sam": inGroup({ run: run("waiting_input", { of: "bo", person: "sam" }) }, [asks("bo")]),
  "bo asks for a click": inGroup({ run: run("waiting_input", { of: "bo" }) }, [
    asks("bo", "run", card("Send it?", { approvalEffectId: "effect" })),
  ]),
  "both ask": inGroup(
    {
      run: run("waiting_input", { of: "ada", trigger: "created", updatedAt: ago(2) }),
      other: run("waiting_input", { of: "bo" }),
    },
    [asks("ada"), asks("bo", "other")],
  ),
  "ada works": inGroup({ run: run("running", { of: "ada", groupReplyOptional: true }) }),
  "ada works for sam": inGroup({
    run: run("running", { of: "ada", person: "sam", groupReplyOptional: true }),
  }),
  "ada works for both": inGroup({
    one: run("running", { of: "ada", person: "sam" }),
    two: run("queued", { of: "ada" }),
    three: run("running", { of: "bo", person: "sam" }),
  }),
  "ada works by itself": inGroup({ run: run("running", { of: "ada", trigger: "routine" }) }),
  "ada works beside": inGroup({
    run: run("running", { of: "ada", trigger: "routine", routine: false }),
  }),
  "ada shows sam the screen": inGroup({
    run: run("waiting_takeover", { of: "ada", person: "sam" }),
  }),
  "ada shows sue the screen": inGroup({ run: run("waiting_takeover", { of: "ada" }) }),
  "cy works": inGroup({ run: run("leased", { of: "cy" }) }),
};

const sue = (words) => ({ text: words });
const place = (name) => `${SPACE}-${name.replaceAll(" ", "-")}`;
const of = (name) => (world, id) => world.id(`${place(name)}-${id}`);
const last = (chat) => chat.messages.length - 1;
/** Ways to send into a chat, each into a copy of its own. */
const WAYS = {
  plainly: () => sue(" And this\n"),
  "as a reply": (id, chat) => ({ ...sue("Blue"), replyToMessageId: id(last(chat)) }),
  "as a transcript": (id) => ({
    meetingTranscript: "Ann: <b>Go on</b> & on",
    expectedThreadId: id("chat"),
  }),
  "with files": (id) => ({ artifactIds: [id("a.png"), id("notes.txt"), id("a.png")] }),
  "with words and a file": (id) => ({ ...sue("Look"), artifactIds: [id("b.jpg")] }),
};
const GROUP_WAYS = {
  plainly: () => sue("Good morning"),
  "to ada": () => sue("@Ada look"),
  "to bo and cy": (_, __, world) => ({
    ...sue("Look"),
    mentions: [world.id(place("bo")), { kind: "bot", id: world.id(place("cy")) }],
  }),
  "as a reply": (id, chat) => ({ ...sue("Blue"), replyToMessageId: id(last(chat)) }),
  "with files": (id) => ({ ...sue("@Ada see"), artifactIds: [id("a.png")] }),
};
/** A Space holds each nonce once. */
const own = (runs, way) =>
  Object.fromEntries(
    Object.entries(runs).map(([name, { clientNonce, ...run }]) => [
      name,
      { ...run, ...(clientNonce && { clientNonce: clientNonce + way }) },
    ]),
  );
const copies = (states, ways, extra) =>
  Object.fromEntries(
    Object.entries(states).flatMap(([state, chat]) =>
      Object.keys(ways).map((way) => [
        `${state} ${way}`,
        { ...chat, ...extra, runs: own(chat.runs, way) },
      ]),
    ),
  );
const PRIVATE = { owner: { conversationMode: "private" }, member: "sue" };
/** A helper of `run` that works on what message 1 began. */
const helped = (more = {}, parent = {}, chat = {}) => ({
  messages: [HI, HELLO],
  runs: {
    run: run("completed", { source: 0, ...parent }),
    helper: run("running", { trigger: "helper", source: 1, parent: "run", aside: true, ...more }),
  },
  files: FILES,
  ...chat,
});
const HELPERS = {
  "helper works": helped(),
  "helper waits": helped({ status: "queued" }),
  "helper is done": helped({ status: "completed" }),
  "helper answered": helped({ botOutcomeReturnedAt: ago(0.1) }),
  "helper of sam": helped({ person: "sam" }),
  "helper of a routine": helped({}, { trigger: "routine" }),
  "helper of a reaction": helped({}, { trigger: "reaction" }),
  "helper of sams run": helped({}, { person: "sam" }),
  "helper in a group": helped(
    { of: "ada" },
    { of: "ada" },
    { group: GROUP, messages: [HI, bot(text("I am Ada"), { of: "ada" })] },
  ),
};
const NOTES = Array.from({ length: 12 }, (_, index) => `line ${index}`).join("\n\n");

const CHATS = {
  ada: { owner: { name: "Ada" } },
  bo: { owner: { name: "Bo", notifyOnFinish: false } },
  cy: { owner: { name: "Cy" } },
  idle: { files: FILES },
  greeted: { messages: [HI, HELLO], files: FILES },
  models: { messages: [HI, HELLO], owner: { modelProvider: "openai", modelId: "gpt-6-luna" } },
  "no models": { messages: [HI, HELLO] },
  private: { ...PRIVATE, messages: [HI, HELLO], files: FILES },
  "private for sam": { owner: PRIVATE.owner, member: "sam" },
  side: { side: true },
  taught: { lesson: "sue" },
  "taught by sam": { lesson: "sam" },
  archived: { owner: { archivedAt: ago(1) } },
  quiet: { owner: { notifyOnFinish: false }, messages: [HI] },
  loud: { owner: { name: "0123456789abcdef0123456789abcdef".slice(0, 24) } },
  hidden: { owner: { access: "selected" }, messages: [HI] },
  nonces: {
    messages: [
      said("sue", text("Before"), { clientNonce: "kept" }),
      said("sue", text("Ran"), { clientNonce: "ran", run: "run" }),
      said("sue", text("Told"), { clientNonce: "told", run: "run" }),
      said("sue", text("Told two"), { clientNonce: "two" }),
      said("sue", text("For people"), { clientNonce: "people" }),
      said("sue", text("Lost"), { clientNonce: "lost" }),
      said("sue", text("Linked"), { clientNonce: "linked", run: "again" }),
      said("sue", text("Odd"), { clientNonce: "odd" }),
    ],
    runs: {
      run: run("completed", { source: 1 }),
      again: run("queued", { source: 1 }),
      screen: run("completed"),
    },
  },
  "nonces at the screen": {
    messages: [said("sue", text("Joined"), { clientNonce: "joined", run: "run" })],
    runs: { run: run("waiting_takeover", { source: 0 }) },
    steering: [[0, "run"]],
  },
  "nonces after the screen": {
    messages: [said("sue", text("Joined"), { clientNonce: "joined", run: "run" })],
    runs: { run: run("waiting_takeover", { source: 0 }) },
  },
  quotes: {
    messages: [
      HI,
      bot(text(`# Plan\n\nFirst **we** go.\n\n- one\n- two\n\n${NOTES}`)),
      said("sam", text("I say this much")),
      bot([text("Mixed"), file("report.pdf"), text("and more")]),
      bot(card("Which one?")),
      bot([{ kind: "text", text: "Kept" }, { kind: "later", x: 1 }, "lost"]),
      said("sue", [file("a.png", "image")]),
    ],
    files: FILES,
  },
  blocks: { messages: EVERY.map((blocks) => bot(blocks)) },
  "said by people": { messages: EVERY.map((blocks) => said("sam", blocks)) },
  picks: { ...PRIVATE, files: FILES },
  devices: { messages: [HI] },
  apps: {},
  routines: { messages: [HI] },
  "busy with routines": { messages: [HI], runs: { run: run("running") } },
  "stopped at": { messages: [HI], runs: { run: run("completed") } },
  ...copies(STATES, WAYS, { files: FILES }),
  "own privately": { ...PRIVATE, messages: [HI], runs: { run: run("running") } },
  "asks privately": { ...PRIVATE, ...waiting([HI], card("Which?")), files: FILES },
  "asks in secret": { ...waiting([HI], card("Which?")), sealed: ["messages", "runs"] },
  "asks with a card before": waiting([HI, bot(card("First?"), { run: "run" })], card("Second?")),
  "asks and is stopped": waiting([HI], card("Which?")),
  "works and is stopped": { messages: [HI], runs: { run: run("running") } },
  "works for sam and is stopped": {
    messages: [HI],
    runs: { run: run("running", { person: "sam" }) },
  },
  ...HELPERS,

  ...copies(GROUP_STATES, GROUP_WAYS, { files: FILES }),
  group: inGroup({}, [], { files: FILES }),
  "group of two": { group: ["ada", "bo"], messages: [HI] },
  "small group": { group: ["ada", "archived"] },
  "archived group": { group: GROUP, owner: { archivedAt: ago(1) } },
  "muted group": { group: GROUP },
  "group to stop": inGroup({ run: run("running", { of: "bo", person: "sam" }) }),
  "group with a helper": inGroup({
    run: run("running", { of: "ada", trigger: "helper", source: 1, aside: true }),
  }),
  "group with routines": inGroup(),
  "group at rest": inGroup(),
};
const { named, seed: add, step } = chats({ space: SPACE, owner: "sue", all: CHATS });

export async function seed(world) {
  for (const person of PEOPLE) await world.person(person);
  await world.organization("sends-org", { sue: "owner", sam: "member", sid: "member" });
  await world.organization("phones-org", { sue: "owner", sol: "member" });
  await world.space(SPACE, "sends-org", ["sue", "sam", "sid"], { isDefault: true });
  for (const person of ["sue", "sam", "sid"]) await world.session(person, person, "sends-org");
  await connect(world, "sue", ["openai", key()], 0);
  await connect(world, "sam", ["openai", key()], 0);
  await connect(world, "sid", ["openai", key()], 0);
  await choice(world, "sue", { provider: "openai", modelId: "gpt-6-luna", credentialId: 0 });
  await choice(world, "sam", { provider: "openai", modelId: "gpt-6-luna", credentialId: 0 });
  const sealed = await add(world);

  const later = new Date(NOW + DAY);
  for (const [name, person, columns] of [
    ["greeted", "sue", { lastReadSeq: 9, unread: true }],
    ["greeted", "sam", { lastReadSeq: 0, muted: true }],
    ["quiet", "sam", { muted: false }],
    ["muted group", "sam", { snoozedUntil: later }],
    ["muted group", "sid", { snoozedUntil: ago(1) }],
  ])
    await world.insert("thread_reads", {
      threadId: world.id(`${named(name)}-chat`),
      userId: world.id(person),
      spaceId: world.id(SPACE),
      unread: false,
      lastReadSeq: -1,
      ...columns,
    });
  await world.insert("bot_members", {
    spaceId: world.id(SPACE),
    botId: world.id(named("hidden")),
    userId: world.id("sid"),
  });
  const app = (name, extra = {}) =>
    world.insert("connections", {
      id: world.id(`app-${name}`),
      spaceId: world.id(SPACE),
      userId: world.id("sue"),
      connectorId: "x",
      provider: name,
      displayName: `App ${name}`,
      status: "connected",
      updatedAt: ago(1),
      ...extra,
    });
  await app("own");
  await app("second");
  await app("revoked", { status: "revoked" });
  await app("sams", { userId: world.id("sam") });
  const organizationId = world.id("sends-org");
  await app("shared", { spaceId: null, userId: null, organizationId });

  const routine = (name, bot, extra = {}) =>
    world.insert("routines", {
      id: world.id(`sends-routine-${name}`),
      spaceId: world.id(SPACE),
      botId: world.id(named(bot)),
      userId: world.id("sue"),
      name,
      prompt: `Do ${name}`,
      crons: ["0 9 * * *"],
      updatedAt: ago(1),
      ...extra,
    });
  await routine("daily", "routines");
  await routine("weekly", "routines", { modelProvider: "openai", modelId: "gpt-6-luna" });
  await routine("busy", "busy with routines");
  await routine("other", "greeted");
  await routine("sams", "routines", { userId: world.id("sam") });
  await routine("private", "private", { memberUserId: world.id("sue") });
  await routine("private of sam", "private", { memberUserId: world.id("sam") });
  await routine("grouped", "ada", { threadId: world.id(`${named("group with routines")}-chat`) });
  const event = (seq, message, payload) =>
    world.insert("events", {
      id: world.id(`sends-nonce-event-${seq}`),
      spaceId: world.id(SPACE),
      threadId: world.id(`${named("nonces")}-chat`),
      botId: world.id(named("nonces")),
      seq,
      type: "thread.message.created",
      payload: JSON.stringify({ messageId: of("nonces")(world, message), ...payload }),
    });
  await event(0, 2, { runIds: [of("nonces")(world, "again")] });
  await event(1, 3, { runIds: [of("nonces")(world, "again"), "gone", of("nonces")(world, "run")] });
  await event(2, 4, { runIds: [] });
  await event(3, 5, {});
  await event(4, 7, { runIds: ["gone"] });
  await world.owner.query(`UPDATE "threads" SET "nextEventSeq" = 5 WHERE "id" = $1`, [
    world.id(`${named("nonces")}-chat`),
  ]);

  // Where others have devices that show notifications, the message goes to them too.
  await world.space("phones", "phones-org", ["sue", "sol"]);
  await world.bot("phones-bot", "sue", "phones", {});
  await world.insert("threads", {
    id: world.id("phones-chat"),
    spaceId: world.id("phones"),
    userId: world.id("sue"),
    botId: world.id("phones-bot"),
  });
  await world.session("sol", "sol", "phones-org");
  await world.insert("push_registrations", {
    userId: world.id("sol"),
    tokenDigest: world.id("digest"),
    sessionId: world.id("session-sol"),
    ciphertext: "text",
    updatedAt: ago(1),
  });
  sealed.push(["event", "sends-nonce-event-1", ["payload"]]);
  world.seal(sealed);
}

const PHONE = "00000000-0000-4000-8000-000000000002";
const MAC = `mac-v1:${PHONE}`;
const DESKTOP = { headers: { "sec-rakazo-native-device": "1" } };
const MOBILE = {
  headers: (world) => ({
    authorization: `Bearer ${world.token("sue")}`,
    origin: "rakazo://",
  }),
};
const HANDED = { native: false };
let count = 0;
const send = (name, given, extra = {}) => {
  count += 1;
  const input = (world) =>
    typeof given === "function" ? given((id) => of(name)(world, id), CHATS[name], world) : given;
  return step("threads/send", name, input, { ...extra, name: `${extra.name ?? ""} ${count}` });
};
const nonce = (clientNonce, more = {}) => ({ text: "Once", clientNonce, ...more });
/** Which of the copies the TypeScript API still answers: a person who is done at the screen. */
const HANDS_BACK =
  /^(screen|takes the screen|ada shows sue the screen) (plainly|as a reply|with|to)/;
const back = (name) =>
  HANDS_BACK.test(name) && !/transcript|to bo and cy/.test(name) ? HANDED : {};
const copiesOf = (states, ways) =>
  Object.keys(states).flatMap((state) =>
    Object.entries(ways).flatMap(([way, given]) => {
      const name = `${state} ${way}`;
      return [send(name, given, back(name))];
    }),
  );
const quoted = (seq, words, comment) => (id) => ({
  messageId: id(seq),
  text: words,
  ...(comment !== undefined && { comment }),
});
const withQuotes =
  (quotes, more = {}) =>
  (id) => ({
    replyQuotes: quotes.map((quote) => quote(id)),
    ...more,
  });
const mention = (kind, id) => (_, __, world) => ({
  text: "See this",
  mentions: [{ kind, id: world.id(id) }],
});
const pick = (more = {}) => ({ app: "Mail", role: "message", label: "From Ann", ...more });
const picked =
  (sources, more = {}) =>
  (id) => ({
    text: "What is this?",
    pointSources: sources.map((source) => ({
      ...source,
      ...(source.imageArtifactId && { imageArtifactId: id(source.imageArtifactId) }),
    })),
    ...(more.artifactIds ? { ...more, artifactIds: more.artifactIds.map(id) } : more),
  });
const SAM = { as: "sam" };
const SID = { as: "sid" };
const helper =
  (more = {}) =>
  (id) => ({
    text: "Faster",
    helperReply: true,
    replyToMessageId: id(1),
    ...more,
  });
const withRoutines = (name, routines, given = {}, extra = {}) => {
  count += 1;
  const clientNonce = `routines-${count}`;
  const input = (world) => ({
    routineIds: routines.map((routine) => world.id(`sends-routine-${routine}`)),
    clientNonce,
    ...(typeof given === "function" ? given((id) => of(name)(world, id), world) : given),
  });
  return step("threads/sendWithRoutines", name, input, { ...extra, name: `${count}` });
};

export const steps = [
  send("idle", {}),
  send("idle", { text: "" }),
  send("idle", { text: "  \n" }),
  send("idle", { text: "Half of \u0000 this \u202e " }),
  send("idle", { text: "Hello" }, SAM),
  send("idle", { text: "Hello" }, SID),
  send("idle", { text: "Hello" }, { as: "cat" }),
  send("idle", { text: "x".repeat(100_000) }),
  send("idle", { text: "x".repeat(100_001) }),
  send("idle", (id) => ({ meetingTranscript: "x".repeat(99_999), expectedThreadId: id("chat") })),
  send("idle", (id) => ({ meetingTranscript: "x".repeat(9_999), expectedThreadId: id("chat") })),
  send("idle", (id) => ({
    meetingTranscript: " Words\n",
    expectedThreadId: id("chat"),
    clientNonce: "recorded",
  })),
  send("idle", (id) => ({
    meetingTranscript: "Words",
    expectedThreadId: id("chat"),
    clientNonce: "recorded",
  })),
  send("idle", { expectedThreadId: "another", text: "Hello" }),
  send("idle", (_, __, world) => ({
    expectedThreadId: world.id(`${named("idle")}-chat`),
    text: "Hello",
  })),
  send("missing", { text: "Hello" }),
  send("archived", { text: "Hello" }),
  send("models", { text: "Hello" }, SID),
  send("no models", { text: "Hello" }, SID),
  send("no models", mention("person", "sam"), SID),
  send("no models", { text: "stop" }, SID),
  send("private", { text: "Hello" }),
  send("private", { text: "Hello" }, SAM),
  send("private for sam", { text: "Hello" }),
  send("side", { text: "Hello" }),
  send("side", (_, __, world) => ({
    text: "Hello",
    sideThreadId: world.id(`${named("side")}-beside`),
  })),
  ...["taught", "taught by sam"].map((name) => send(name, { text: "Hello" })),

  // Who is told of it.
  send("greeted", { text: "Look **here**, [this](https://example.com) works" }),
  send("quiet", { text: "Hello" }),
  send("loud", { text: `${"long ".repeat(50)}end` }),
  send("hidden", { text: "Hello" }),
  send("hidden", mention("person", "sid")),
  send("greeted", { text: "👍" }),
  send("greeted", (id) => ({ text: "👍", replyToMessageId: id(1) })),
  send("greeted", nonce("call:abc:1")),
  send("muted group", { text: "Hello all" }),

  // Sent again.
  ...["kept", "ran", "told", "two", "people", "lost", "linked", "odd", "new", "new"].map((name) =>
    send("nonces", nonce(name)),
  ),
  send("nonces", nonce("new", { text: "Other words" }), SAM),
  send("nonces", nonce("n".repeat(200))),
  send("nonces", nonce("n".repeat(201))),
  send("nonces at the screen", nonce("joined"), HANDED),
  send("nonces at the screen", (id) => ({
    clientNonce: "joined",
    meetingTranscript: "Words",
    expectedThreadId: id("chat"),
  })),
  send("nonces after the screen", nonce("joined")),
  send("nonces after the screen", (id) => ({
    clientNonce: "joined",
    meetingTranscript: "Words",
    expectedThreadId: id("chat"),
  })),
  send("group", nonce("one", { text: "@Ada and @Bo" })),
  send("group", nonce("one")),

  ...copiesOf(STATES, WAYS),
  ...copiesOf(GROUP_STATES, GROUP_WAYS),
  send("own privately", { text: "And this" }),
  send("asks privately", picked([pick()], { text: "Blue" })),
  send("asks in secret", { text: "Blue" }),
  send("asks with a card before", { text: "Blue" }),
  send("asks with a card before", (id) => ({ text: "Green", replyToMessageId: id(1) })),
  send("asks and is stopped", { text: "stop" }, HANDED),
  send("works and is stopped", { text: "Stop." }, HANDED),
  send("works for sam and is stopped", { text: "stop" }, HANDED),
  send("works and is stopped", { text: "stop it now" }),
  send("works and is stopped", withQuotes([quoted(0, "Hi")], { text: "stop" })),
  send("stopped at", { text: "stop" }),
  send("group to stop", { text: "stop" }, HANDED),
  send("group with a helper", { text: "stop" }, HANDED),
  send("group with a helper", { text: "go on" }),
  send("group at rest", { text: "stop" }),

  // For people.
  send("greeted", mention("person", "sam")),
  send("greeted", mention("person", "sue")),
  send("greeted", mention("person", "cat")),
  send("greeted", mention("group", "x")),
  send("greeted", mention("routine", "x")),
  send("greeted", (_, __, world) => ({
    text: "Both",
    mentions: [
      { kind: "person", id: world.id("sam") },
      { kind: "bot", id: world.id(named("greeted")) },
    ],
  })),
  send("private", mention("person", "sam")),
  send("group", mention("person", "sam")),
  send("group", mention("person", "cat")),
  send("group", { text: "@sam and @sid" }),
  send("group", { text: "@everyone" }),
  send("group", { text: "Ada, are you there?" }),
  send("group", { text: "Hello" }, SAM),
  send("group", { text: "@Ada" }, SID),
  send("group of two", { text: "Hello" }),
  send("group of two", { text: "@Cy" }),
  send("small group", { text: "Hello" }),
  send("archived group", { text: "Hello" }),

  // With apps.
  ...["own", "shared", "revoked", "sams", "missing"].map((name) =>
    send("apps", mention("connector", `app-${name}`)),
  ),
  send("apps", (_, __, world) => ({
    mentions: ["second", "own", "second"].map((name) => ({
      kind: "connector",
      id: world.id(`app-${name}`),
    })),
  })),
  send("group", mention("connector", "app-own")),

  // With files.
  send("greeted", (id) => ({ artifactIds: [id("a.png")], imageHandling: "file" })),
  send("greeted", (id) => ({ artifactIds: [id("a.png")], imageHandling: "confirm" }), HANDED),
  send("greeted", { text: "Hello", artifactIds: [], imageHandling: "confirm" }),
  send("greeted", { text: "Hello", imageHandling: "file" }),
  send("greeted", { artifactIds: ["missing"] }),
  send("greeted", (_, __, world) => ({ artifactIds: [of("idle")(world, "a.png")] })),
  send("greeted", { artifactIds: Array.from({ length: 21 }, (_, index) => `${index}`) }),
  send("greeted", { artifactIds: Array.from({ length: 20 }, (_, index) => `${index}`) }),
  send("group", (_, __, world) => ({ artifactIds: [of("greeted")(world, "a.png")] })),
  send("group", (id) => ({ text: "@Bo", artifactIds: [id("notes.txt")] })),

  // Picked on the screen.
  send("picks", picked([pick()])),
  send("picks", (id) => ({ pointSources: [pick({ text: "So" })], artifactIds: [id("a.png")] })),
  send(
    "picks",
    picked(
      [
        pick({
          app: "\u202eMail\u0007 app",
          label: "a\n\nb",
          text: " x  \n\n\n\ny\t<b>\u0000</b>  ",
          context: "\u200f",
          windowTitle: "W".repeat(200),
          pageTitle: "\u0001",
          pageUrl: "https://example.com/a%20b/?token=1#x",
        }),
        pick({ role: "image", imageArtifactId: "a.png", pageUrl: "http://example.com/" }),
        pick({ role: "link", pageUrl: "https://ann:word@example.com/", label: "\u202e" }),
        pick({ role: "cell", app: "\u202e", pageUrl: "not a page" }),
      ],
      { artifactIds: ["a.png", "notes.txt"] },
    ),
  ),
  send("picks", picked([pick({ text: "password: hunter2hunter2" })])),
  send("picks", picked([pick({ pageUrl: "https://example.com/?api_key=sk-abcdefghijklmnop" })])),
  send("picks", picked([pick({ role: "image", imageArtifactId: "a.png" })])),
  send(
    "picks",
    picked([pick({ role: "image", imageArtifactId: "notes.txt" })], {
      artifactIds: ["notes.txt"],
    }),
  ),
  send(
    "picks",
    picked([pick({ role: "image", imageArtifactId: "a.png" })], {
      artifactIds: ["a.png"],
      imageHandling: "file",
    }),
  ),
  send("picks", picked([])),
  send("greeted", picked([pick()])),
  send("group", picked([pick()])),
  send("picks", picked([pick()], { text: "stop" })),

  // From an app on a device of its own.
  ...["group", "private", "greeted"].flatMap((name) =>
    [MAC, PHONE].flatMap((nativeCalendarDeviceKey) =>
      [DESKTOP, MOBILE, {}].map((app) =>
        send(name, { text: "From here", nativeCalendarDeviceKey }, app),
      ),
    ),
  ),
  withRoutines("routines", ["daily"], { text: "From here", nativeCalendarDeviceKey: MAC }, DESKTOP),

  // Quoting.
  ...[1, 2, 3, 4, 5, 6].flatMap((seq) => [
    send("quotes", (id) => ({ text: "Yes", replyToMessageId: id(seq) })),
  ]),
  ...[
    [1, "First we go."],
    [1, "Plan"],
    [1, "one\ntwo"],
    [1, "not there"],
    [2, "say this"],
    [2, "say  that"],
    [3, "and more"],
    [4, "Which"],
    [5, "Kept"],
  ].flatMap(([seq, words]) => [
    send("quotes", (id) => ({ text: "Yes", replyToMessageId: id(seq), replyQuote: words })),
    send("quotes", withQuotes([quoted(seq, words, "Why?")], { text: "Yes" })),
    send("quotes", withQuotes([quoted(seq, words)])),
  ]),
  send("quotes", { text: "Yes", replyQuote: "First" }),
  send("quotes", { text: "Yes", replyToMessageId: "gone" }),
  send("quotes", { text: "Yes", replyToMessageId: "gone", replyQuote: "First" }),
  send("quotes", { text: "Yes", replyToMessageId: "gone", helperReply: true }),
  send("quotes", (id) => ({ text: "Yes", replyToMessageId: id(3), fromPage: true })),
  send(
    "quotes",
    withQuotes(
      [quoted(2, "much", "How much?"), quoted(1, "lost", "And?"), quoted(1, "two"), quoted(9, "x")],
      { text: " All of it " },
    ),
  ),
  send("quotes", withQuotes([quoted(1, "lost"), quoted(9, "x", " ")], { text: " " })),
  send("quotes", withQuotes([quoted(1, "lost", "So?")])),
  send("quotes", (id) => ({
    ...withQuotes([quoted(1, "lost")])(id),
    artifactIds: [id("a.png")],
  })),
  send("quotes", (id) => ({
    ...withQuotes([quoted(1, "two", "x")])(id),
    replyToMessageId: id(2),
    replyQuote: "much",
    clientNonce: "quoted",
  })),
  ...EVERY.flatMap((_, seq) => [
    send("blocks", (id) => ({ text: "Yes", replyToMessageId: id(seq) })),
    send("blocks", (id) => ({ text: "Yes", replyToMessageId: id(seq), fromPage: true })),
  ]),
  ...EVERY.map((_, seq) =>
    send("said by people", (id) => ({ text: "Yes", replyToMessageId: id(seq) })),
  ),

  // To helpers.
  ...Object.keys(HELPERS).flatMap((name) => [
    send(name, helper({ clientNonce: "help" })),
    send(name, helper({ clientNonce: "help" })),
    send(name, helper(), SAM),
  ]),
  send("helper works", helper(), SID),
  send("helper works", helper({ text: " " })),
  send("helper works", helper({ text: "stop" })),
  send("helper works", helper({ replyToMessageId: undefined })),
  send("helper works", (id) => ({ ...helper()(id), replyToMessageId: id(0) })),
  send("helper works", (id) => ({ ...helper()(id), artifactIds: [id("a.png")] })),
  send("helper works", (id) => ({ ...helper()(id), mentions: ["x"] })),
  send("helper works", (id) => ({ ...helper()(id), mentions: [] })),
  send("helper works", helper({ replyQuote: "there" })),
  send("helper works", helper({ fromPage: true })),
  send("helper works", helper({ meetingTranscript: "Words" })),
  send("helper works", (id) => ({ text: "And this", replyToMessageId: id(1) })),

  // With routines.
  withRoutines("routines", ["daily", "weekly", "daily"], { text: "Hello" }),
  withRoutines("routines", ["daily"], { text: "Again", clientNonce: "twice" }),
  withRoutines("routines", ["daily"], { text: "Again", clientNonce: "twice" }),
  withRoutines("routines", ["weekly"], { text: "Again", clientNonce: "twice" }),
  withRoutines("routines", ["weekly", "daily"], { clientNonce: "only" }),
  withRoutines("routines", ["weekly", "daily"], { clientNonce: "only" }),
  withRoutines("routines", ["weekly"], { clientNonce: "only", text: "Now with words" }),
  withRoutines("routines", ["daily"], { clientNonce: "said", text: " " }),
  withRoutines("routines", ["daily", "missing"], { text: "Hello" }),
  withRoutines("routines", ["sams"], { text: "Hello" }),
  withRoutines("routines", ["sams"], { text: "Hello" }, SAM),
  withRoutines("routines", ["daily"], { text: "Hello" }, SID),
  withRoutines("routines", ["daily"], {}, SID),
  withRoutines("routines", [], { text: "Hello" }),
  withRoutines("routines", ["other", "private", "grouped"], { text: "Hello" }),
  withRoutines("routines", ["private of sam"], {}),
  withRoutines("missing", ["daily"], {}),
  withRoutines("missing", ["daily"], { text: "Hello" }),
  withRoutines("busy with routines", ["busy"], { text: "stop" }),
  withRoutines("busy with routines", ["busy"], { text: "And this" }),
  withRoutines("routines", ["daily"], (id) => withQuotes([quoted(0, "Hi", "Why?")])(id)),
  withRoutines("routines", ["daily"], (id) => withQuotes([quoted(0, "lost")])(id)),
  withRoutines("group with routines", ["grouped", "daily"], { text: "@Ada look" }),
  withRoutines("group with routines", ["grouped"], (_, world) => ({
    mentions: [{ kind: "person", id: world.id("cat") }],
    text: "Hello",
  })),
  withRoutines("helper works", ["daily"], (id) => helper()(id)),
  withRoutines(
    "greeted",
    ["daily"],
    (id) => ({
      artifactIds: [id("a.png")],
      imageHandling: "confirm",
    }),
    HANDED,
  ),

  ...[{ text: "Hello" }, { text: "👍" }].map((given, index) => ({
    call: "threads/send",
    name: `threads/send where others have phones ${index}`,
    as: "sue",
    headers: (world) => ({ "x-rakazo-space-id": world.id("phones") }),
    input: (world) => ({ botId: world.id("phones-bot"), ...given }),
    // The phone is told after the answer, and first the bot's picture is drawn.
    goesOn: 2_000,
  })),
  {
    call: "threads/send",
    name: "threads/send a file where others have phones",
    as: "sue",
    headers: (world) => ({ "x-rakazo-space-id": world.id("phones") }),
    input: (world) => ({ botId: world.id("phones-bot") }),
  },
];
