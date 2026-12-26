// The email of bots: who sees which mailbox, its threads by folder, label and search, what is done
// with them, and the addresses bots have and may write to.
import { ago } from "../world.mjs";

const PEOPLE = ["reader", "other", "strict", "locked", "plain"];
const FILE = { name: "a.txt", artifactId: "file", mimeType: "text/plain", size: 5 };

export async function seed(world) {
  for (const person of PEOPLE)
    await world.person(person, {
      labs: person === "plain" ? [] : ["mail"],
      botEmailOwnerApprovals: person !== "strict",
    });
  await world.organization("firm", { reader: "owner", other: "member", plain: "member" });
  await world.organization("bound", { locked: "owner", strict: "member" });
  await world.owner.query(
    `UPDATE "organization" SET "allowPermanentApprovals" = false WHERE "id" = $1`,
    [world.id("bound")],
  );
  await world.space("work", "firm", ["reader", "other", "plain"], { isDefault: true });
  await world.space("aside", "firm", ["reader"]);
  await world.space("shut", "bound", ["locked", "strict"], { isDefault: true });
  for (const person of PEOPLE)
    await world.session(person, person, ["locked", "strict"].includes(person) ? "bound" : "firm");

  const bot = async (name, person, extra = {}, space = "work") => {
    await world.bot(name, person, space, extra);
    const of = { spaceId: world.id(space), userId: world.id(person) };
    await world.thread(`chat-${name}`, name, of);
  };
  const address = (name, allowedRecipients = []) =>
    world.insert("bot_email_addresses", {
      name: `${world.tag}-${name}`,
      botId: world.id(name),
      allowedRecipients,
    });
  await bot("main", "reader", { name: "Main", avatarSet: "matte" });
  await address("main", ["Kept@example.com", "old@Example.com"]);
  await bot("pinned", "reader", { name: "Zeta", pinned: true });
  await address("pinned");
  await bot("quiet", "reader", { name: "Alpha" });
  await address("quiet");
  await bot("bare", "reader");
  await bot("bare-too", "reader");
  await bot("archived", "reader", { archivedAt: ago(1) });
  await address("archived");
  await bot("theirs", "other");
  await address("theirs");
  await bot("far", "reader", {}, "aside");
  await address("far");
  await bot("bound", "locked", {}, "shut");
  await address("bound", ["held@example.com"]);
  await bot("careful", "strict", {}, "shut");
  await address("careful", ["held@example.com"]);

  let count = 0;
  const sealed = [];
  const email = async (name, bot, extra = {}) => {
    const { hidden, ...row } = extra;
    count += 1;
    await world.insert("bot_email_messages", {
      id: world.id(name),
      spaceId: world.id("work"),
      botId: world.id(bot),
      key: name,
      messageId: `<${name}@mail.example>`,
      references: [],
      fromAddress: `${name}@mail.example`,
      fromName: `From ${name}`,
      to: ["main@bots.example"],
      cc: [],
      subject: `About ${name}`,
      text: `Text of ${name}`,
      verified: true,
      receivedAt: ago(20 - count / 10),
      searchTokens: [],
      ...row,
      ...(row.threadId ? { threadId: world.id(row.threadId) } : {}),
    });
    if (hidden)
      sealed.push(["botEmailMessage", name, ["fromAddress", "fromName", "subject", "text"]]);
  };
  const sent = { sent: true, readAt: ago(1), fromName: "Main", fromAddress: "main@bots.example" };
  await email("first", "main", { text: `  The\n\n quarterly\treport ${"long ".repeat(60)}` });
  await email("answer", "main", { threadId: "first", ...sent, subject: "Re: About first" });
  await email("again", "main", {
    threadId: "first",
    references: ["<first@mail.example>", "<answer@mail.example>"],
    fromName: "",
    cc: ["one@example.com", "two@example.com"],
    attachments: JSON.stringify([FILE, { name: "refused.exe" }]),
  });
  await email("read", "main", { readAt: ago(2), subject: "", hidden: true });
  await email("read-later", "main", { threadId: "read", readAt: ago(2), subject: "Late" });
  await email("put-away", "main", { archivedAt: ago(1), hidden: true, text: "50% of a_b \\ off" });
  await email("half-away", "main", { archivedAt: ago(1) });
  await email("half-back", "main", { threadId: "half-away", text: "Report of 50 percent, axb" });
  await email("written", "main", { ...sent, threadId: "written", text: "東京の報告 REPORT" });
  await email("odd-files", "main", {
    attachments: JSON.stringify([{ name: "x", artifactId: null }]),
    fromName: "From first",
    verified: false,
    messageId: null,
  });
  await email("extra-files", "main", {
    attachments: JSON.stringify([
      { ...FILE, more: 1 },
      { name: "y", size: 5 },
    ]),
    hidden: true,
    text: "東京の報告です. Straße İstanbul report",
  });
  await email("same-time", "main", { receivedAt: ago(3) });
  await email("same-time-too", "main", { receivedAt: ago(3), threadId: "same-time" });
  await email("pinned-one", "pinned", { hidden: true, subject: "Report to Zeta" });
  // A thread of another bot with the same id is another thread.
  await email("pinned-two", "pinned", { threadId: "first", readAt: ago(1), text: "report" });
  for (let index = 0; index < 60; index += 1)
    await email(`many-${index}`, "quiet", { archivedAt: ago(1), text: `Report number ${index}` });
  await email("lost", "archived");
  await email("private", "theirs", { hidden: true, text: "Their report" });
  await email("away", "far", { spaceId: world.id("aside") });
  await world.seal(sealed);

  const label = (name, bot, extra = {}) =>
    world.insert("email_labels", {
      id: world.id(`label-${name}`),
      spaceId: world.id("work"),
      botId: world.id(bot),
      name,
      createdAt: ago(5),
      ...extra,
    });
  await label("b-late", "main", { color: "#ff0000" });
  await label("A-early", "main");
  await label("ä-odd", "main");
  await label("theirs", "theirs");
  await label("zeta", "pinned");
  const put = (message, name) =>
    world.insert("bot_email_message_labels", {
      messageId: world.id(message),
      labelId: world.id(`label-${name}`),
    });
  await put("first", "b-late");
  await put("again", "A-early");
  await put("put-away", "A-early");
  await put("pinned-one", "zeta");
}

const call = (path, as, input, extra = {}, space) => ({
  call: path,
  name: `${path} ${as} ${extra.name ?? JSON.stringify(input) ?? ""}`,
  as,
  input: (world) => {
    const given = { ...input };
    for (const name of ["mailboxId", "threadId", "botId", "throughMessageId", "labelId"])
      if (typeof given[name] === "string") given[name] = world.id(given[name]);
    if (given.labelIds) given.labelIds = given.labelIds.map((id) => world.id(id));
    if (given.claims !== undefined) {
      // Nobody gets a name twice, so each world claims its own.
      const own = given.claims.startsWith("!") ? "" : `${world.tag}-`;
      given.name = given.claims.replace("!", "").replace(/(?=\S)/, own);
      delete given.claims;
    }
    return input && given;
  },
  ...(space ? { headers: (world) => ({ "x-rakazo-space-id": world.id(space) }) } : {}),
  ...extra,
});
const threads = (input, extra, as = "reader") => call("mail/threads", as, input, extra);
const FOLDERS = ["inbox", "unread", "sent", "archived"];

const lists = [
  ...["reader", "other", "plain", "strict"].map((as) => call("mail/mailboxes", as)),
  call("mail/mailboxes", "reader", undefined, { name: "elsewhere" }, "aside"),
  ...FOLDERS.flatMap((folder) => [
    threads({ folder }),
    threads({ folder, mailboxId: "main" }),
    threads({ folder, mailboxId: "main", limit: 2 }),
    threads({ folder, search: "report" }),
    threads({ folder, mailboxId: "quiet", limit: 3, search: "number" }),
  ]),
  threads({}),
  threads({}, {}, "other"),
  threads({}, {}, "plain"),
  threads({}, {}, "strict"),
  ...["bare", "archived", "theirs", "far", "missing"].map((mailboxId) => threads({ mailboxId })),
  ...["label-b-late", "label-A-early", "label-theirs", "label-zeta", "missing"].flatMap(
    (labelId) => [
      threads({ labelId }),
      threads({ labelId, folder: "sent", search: "report" }),
      threads({ labelId, mailboxId: "main" }),
    ],
  ),
  ...[
    "REP",
    "quarterly",
    "50%",
    "a_b",
    "\\",
    "東京",
    "報告",
    "!!",
    "straße",
    "İstanbul",
    "mail.example",
  ]
    .concat(["zeta", "about first", "From first", " ", "", "nothing", "50 percent", "first@mail"])
    .flatMap((search) => ["inbox", "archived"].map((folder) => threads({ search, folder }))),
  threads({ limit: 0 }),
  threads({ folder: "spam" }),
  threads({ limit: 100, folder: "archived" }),
];
const opened = [
  ...["first", "read", "put-away", "half-away", "written", "odd-files", "extra-files", "same-time"],
  ...["answer", "missing", "pinned-one"],
].map((threadId) => call("mail/thread", "reader", { mailboxId: "main", threadId }));
const others = [
  call("mail/thread", "reader", { mailboxId: "pinned", threadId: "first" }),
  call("mail/thread", "reader", { mailboxId: "theirs", threadId: "private" }),
  call("mail/thread", "other", { mailboxId: "theirs", threadId: "private" }),
  call("mail/thread", "plain", { mailboxId: "theirs", threadId: "private" }),
];
const labels = [
  ...["main", "bare", "theirs", "archived"].map((mailboxId) =>
    call("mail/labels/list", "reader", { mailboxId }),
  ),
  ...[
    { name: " New " },
    { name: "New", color: null },
    { name: "New one", color: " #fff " },
    { name: "\u202eTurned" },
    { name: " " },
    { name: "n".repeat(61) },
    { name: "a-early", color: "c".repeat(33) },
    { name: "a-early" },
  ].map((label) => call("mail/labels/create", "reader", { mailboxId: "main", ...label })),
  call("mail/labels/create", "reader", { mailboxId: "theirs", name: "Mine" }),
  call("mail/labels/create", "plain", { mailboxId: "main", name: "Mine" }),
  ...[
    ["first", ["label-ä-odd", "label-A-early", "label-ä-odd"]],
    ["first", ["label-theirs"]],
    ["first", ["label-A-early", "missing"]],
    ["missing", ["label-A-early"]],
    ["missing", []],
    ["read", ["label-b-late"]],
    ["put-away", []],
  ].map(([threadId, labelIds]) =>
    call("mail/labels/setOnThread", "reader", { mailboxId: "main", threadId, labelIds }),
  ),
  call("mail/labels/setOnThread", "other", { mailboxId: "main", threadId: "first", labelIds: [] }),
  call(
    "mail/thread",
    "reader",
    { mailboxId: "main", threadId: "first" },
    { name: "relabelled", unordered: true },
  ),
  ...["label-A-early", "label-A-early", "label-theirs"].map((labelId) =>
    call("mail/labels/delete", "reader", { mailboxId: "main", labelId }),
  ),
  threads({ labelId: "label-A-early" }, { name: "of a label that is gone" }),
];
const state = (threadId, extra, as = "reader") =>
  call("mail/setThreadState", as, { mailboxId: "main", threadId, ...extra });
const states = [
  state("first", { read: true, throughMessageId: "first" }),
  state("first", { read: true, throughMessageId: "missing" }),
  state("first", { read: true, throughMessageId: "read" }),
  state("first", { read: true }),
  state("first", { read: true }),
  state("first", { read: false, archived: true }),
  state("first", { archived: false, throughMessageId: "answer" }),
  state("same-time", { archived: true, throughMessageId: "same-time" }),
  state("read", { read: false, archived: false }),
  state("missing", { read: true }),
  state("first", {}),
  state("first", { read: true }, "other"),
  threads({ folder: "unread" }, { name: "after" }),
];
const draft = { mailboxId: "main", to: ["who@example.com"], text: "Hello" };
const sends = [
  call("mail/send", "reader", draft),
  call("mail/send", "reader", { ...draft, mailboxId: "theirs" }),
  call("mail/send", "reader", { ...draft, to: ["nobody"] }),
  call("mail/send", "plain", draft),
];

const claim = (as, botId, claims, space) =>
  call("bots/claimEmailAddress", as, { botId, claims }, {}, space);
const allow = (as, botId, address, allow) =>
  call("bots/setEmailRecipient", as, { botId, address, allow });
const addresses = [
  ...["main", "bare", "pinned", "theirs", "archived", "missing"].map((botId) =>
    call("bots/emailAddress", "reader", { botId }),
  ),
  call("bots/emailAddress", "locked", { botId: "bound" }),
  call("bots/emailAddress", "strict", { botId: "careful" }),
  call("bots/emailAddress", "other", { botId: "main" }),
  ...["reader", "other", "plain", "locked"].map((as) => call("bots/emailAddresses", as)),
  claim("other", "bare", "stolen"),
  claim("reader", "missing", "bare"),
  claim("reader", "bare", "main"),
  claim("reader", "bare", "!x"),
  claim("reader", "bare", "!support"),
  claim("reader", "bare", "a..b"),
  claim("reader", "bare", " Bare.One "),
  claim("reader", "bare", "bare.one"),
  claim("reader", "bare", "another"),
  claim("reader", "bare-too", "bare.one"),
  call("bots/emailAddresses", "reader", undefined, { name: "after" }),
  allow("reader", "main", "New@EXAMPLE.com", true),
  allow("reader", "main", "New@example.com", true),
  allow("reader", "main", "Kept@example.com", false),
  allow("reader", "main", "nobody", true),
  allow("reader", "main", "old@example.com", false),
  allow("reader", "archived", "a@example.com", true),
  allow("reader", "bare-too", "a@example.com", true),
  allow("other", "main", "a@example.com", true),
  allow("locked", "bound", "a@example.com", true),
  allow("locked", "bound", "held@example.com", false),
  allow("strict", "careful", "a@example.com", true),
  allow("strict", "careful", "held@example.com", false),
  call("bots/emailAddress", "reader", { botId: "main" }, { name: "after" }),
];

export const steps = [...lists, ...opened, ...others, ...labels, ...states, ...sends, ...addresses];
export const tables = ["bot_email_messages", "email_labels"];
export const queries = {
  addresses: `SELECT to_jsonb(address) AS row FROM "bot_email_addresses" AS address WHERE address."name" LIKE $1`,
  labelled: `SELECT to_jsonb(held) AS row FROM "bot_email_message_labels" AS held WHERE held."messageId" LIKE $1`,
};
