// What people answer on the cards that runs wait on: questions, permissions and requests for
// logins, codes and other secrets.
import { ALLOW, ask, text } from "../../blocks.mjs";
import {
  asking,
  bot,
  card,
  chats,
  choices,
  run,
  said,
  queries as shared,
  waiting,
  YES_NO,
} from "../../chats.mjs";
import { ago } from "../../world.mjs";
import { opened, stored } from "../vault.mjs";

const SPACE = "answers";
const HI = said("una", text("Hi"));
const ALWAYS = [ALLOW[0], { id: "always", label: "Always allow" }, ALLOW[1]];

/** A chat, with what is answered there in turn. */
const CASES = {};
const of = (value, ...at) => (typeof value === "function" ? value(...at) : value);
function on(name, spec, ...answers) {
  CASES[name] = { spec, answers };
}

// Questions.
const ANSWERED = {
  "asks with choices": "yes",
  "declines by label": " no ",
  "asks with other choices": "a",
  "asks to allow": "allow",
  "asks for a secret": "s3cret",
  "asks in a routine with choices": "GO ON",
};
for (const [name, spec] of Object.entries(asking("una", "uri"))) {
  const at = { card: spec.messages.length - 1 };
  on(name, spec, [ANSWERED[name] ?? " Yes\u0000 please\n", at], ["Again", at]);
}
on("asks uri himself", asking("una", "uri")["asks uri"], ["Yes", { as: "uri" }]);
on(
  "is asked wrongly",
  { ...waiting([HI], card("Shall I?")), effects: [["request_secret", undefined, "intended"]] },
  ["Yes", { as: "uri" }],
  ["Yes", { as: "ugo", native: false }],
  ["Yes", { card: 0 }],
  ["Yes", { card: "missing" }],
  ["Yes", { run: "missing" }],
  ["Yes", { chat: "asks" }],
  ["Yes", { chat: "missing" }],
  { answer: "Yes", approvalEffectId: "effect" },
  { answer: "Yes", expectedThreadId: "another" },
  { answer: "", fields: [{ label: "Username", value: "u", hidden: false }] },
  { answer: "Yes", username: "u" },
  { answer: "Yes", username: "u", remember: false },
  { answer: "Yes", remember: false },
  { answer: "", dismiss: true },
  { answer: "Yes", dismiss: true },
  { answer: { selectedIds: ["a"] } },
  { answer: { selectedIds: [], otherAnswer: "Neither" } },
  { answer: { selectedIds: [] } },
  "",
  (_world, at) => ({ answer: "Yes", expectedThreadId: at("chat") }),
);
on(
  "asks a group",
  {
    group: ["asked by hand", "asked beside"],
    messages: [HI, bot(card("Which?"), { of: "asked by hand", run: "run" })],
    runs: { run: run("waiting_input", { of: "asked by hand" }) },
  },
  "This",
);
on("asked beside", {});
on("asked by hand", {}, ["Yes", { chat: "asks a group" }]);
on(
  "asks privately",
  { owner: { conversationMode: "private" }, member: "una", ...waiting([HI], card("?")) },
  "Yes",
);
on("asks with a nonce", waiting([HI], card("Shall I?")), { answer: "Yes", clientNonce: "send:1" });
on(
  "asks for something else",
  waiting([HI], [text("So"), ask("Before", { status: "answered", answer: "x" }), card("And?")]),
  "Go on",
);
on("asks to click", waiting([HI], card("Do it?", { actions: ALWAYS })), "allow");
on(
  "asks for another",
  waiting([HI], card("Do it?", { approvalEffectId: "x", actions: YES_NO })),
  "yes",
);

// In a call.
const CALL = { clientNonce: "call:one:1" };
on(
  "asks aloud",
  waiting([HI], card("Shall I?")),
  { answer: " Yes\u0000 ", ...CALL },
  {
    answer: "Yes",
    ...CALL,
  },
);
on("asks aloud with choices", waiting([HI], card("Shall I?", { actions: YES_NO })), {
  answer: "go on",
  clientNonce: "call:one:two:2",
});
on("greets aloud", waiting([], card("Who are you?"), { trigger: "created" }), [
  { answer: "Una", clientNonce: "call:one:3" },
  { card: 0 },
]);
on("asks aloud for nobody", waiting([HI], card("Shall I?")), {
  answer: "Yes",
  clientNonce: "call::4",
});
on(
  "asks aloud for a click",
  waiting([HI], card("Do it?", { approvalEffectId: "x", actions: ALLOW })),
  {
    answer: "allow",
    clientNonce: "call:one:5",
  },
);
on("asks aloud for a secret", waiting([HI], card("Key?", { input: "secret" })), {
  answer: "s3cret",
  clientNonce: "call:one:6",
});

// Several at once.
const OPTIONS = [
  { id: "one", label: "First  choice" },
  { id: "two", label: "Second" },
  { id: "three", label: "" },
  { id: "agent-import", label: "Bring my old assistant" },
];
const several = (more) =>
  waiting([HI], card(" Which? ", { actions: OPTIONS, multiple: true }), more);
const picks = (selectedIds, otherAnswer, extra) => ({
  answer: { selectedIds, ...(otherAnswer && { otherAnswer }) },
  ...extra,
});
on(
  "offers several",
  several({
    checkpoint: choices([
      { id: "two", label: "The second" },
      { id: "one", label: 1 },
    ]),
  }),
  picks(["one", "gone"]),
  picks(["one", "one"]),
  picks(["agent-import"]),
  picks(["one"], undefined, { clientNonce: "send:2" }),
  picks(["one"], undefined, { approvalEffectId: "x" }),
  picks(["one"], undefined, { dismiss: true }),
  picks(["one", "two", "three", "four", "five"]),
  picks([], " "),
  picks(["two", "one"], " and\nmore "),
  picks(["one"]),
);
on("offers several or none", several(), picks([], "Neither"));
on("offers several at once", several(), picks(["three", "two"]));
on(
  "offers several in a routine",
  several({ trigger: "routine", prompt: "Pick" }),
  picks(["one"], "or"),
);
on("offers several to one", several(), "second");
on(
  "offers one",
  waiting([HI], card("Which?", { actions: OPTIONS })),
  picks(["one"]),
  "agent-import",
);
on("offers nothing", waiting([HI], card("Which?", { multiple: true })), picks([], "This"), "This");
on(
  "offers several permissions",
  waiting([HI], card("Do it?", { approvalEffectId: "x", actions: ALLOW, multiple: true })),
  picks(["allow"]),
);

// For helpers in the background, which ask under the message that had them start.
const helper = (more) =>
  waiting([HI], card("Shall I?"), { trigger: "helper", aside: true, ...more });
on("helper asks", helper({ source: 0 }), "Yes", "Again");
on("helper asks to click", helper({ source: 0, prompt: "Work" }), { answer: "Yes", ...CALL });
on("helper asks for nothing", helper(), "Yes");
on("another asks aside", helper({ source: 0, trigger: "routine" }), "Yes");
on("helper of another", helper(), "Yes");

// Permissions.
const json = (value) => (typeof value === "string" ? value : JSON.stringify(value));
/** A run that asks before it does something. */
const may =
  (kind, request, shown, { effect, run, ...more } = {}) =>
  (id, world) => ({
    ...waiting(
      [HI],
      card("Do it?", {
        approvalEffectId: id("effect-it"),
        actions: ALWAYS,
        ...of(shown, id, world),
      }),
      run,
    ),
    effects: [
      ["it", kind, "intended", { request: json(of(request, id, world)), ...of(effect, id, world) }],
    ],
    ...more,
  });
const it = (_, at) => at("effect-it");
on("allows once", may("make_page", { a: 1 }), "allow", "deny");
on("denies", may("make_page", { a: 1 }), "deny");
on("allows for good", may("make_page", { a: 1 }), "always");
on("allows for good again", may("make_page", { a: 1 }), "always");
on("allows in a routine", may("make_page", {}, {}, { run: { trigger: "routine" } }), "always");
on(
  "allows what was seen",
  may("make_page", {}),
  { answer: "allow", approvalEffectId: "another" },
  "maybe",
  "Allow",
  "always_any_site",
  { answer: "allow", clientNonce: "call:two:1" },
  { answer: "allow", username: "u" },
  { answer: "", dismiss: true },
  (world, at) => ({ answer: "allow", approvalEffectId: it(world, at), clientNonce: "send:3" }),
);
on("allows once at most", may("make_page", {}, { actions: ALLOW }), "always", "allow");
on("allows each time", may("Request_Secret", {}), "always");
on("allows the end of a tool", may("mcp__x__resume", {}), "always");
on("allows what is settled", may("make_page", {}, {}, { effect: { status: "approved" } }), "allow");
on(
  "allows nothing",
  waiting([HI], card("Do it?", { approvalEffectId: "gone", actions: ALLOW })),
  "allow",
);
on(
  "allows for another run",
  (_id, world) => ({
    ...waiting(
      [HI],
      card("Do it?", { approvalEffectId: world.id("answers-denies-effect-it"), actions: ALLOW }),
    ),
  }),
  "allow",
);
on("denied for good", may("denied_tool", {}), "always");
on(
  "allows beside another block",
  (id) => ({
    ...may("make_page", {})(id),
    messages: [
      HI,
      bot(
        [
          { kind: "later", x: 1 },
          card("Do it?", { approvalEffectId: id("effect-it"), actions: ALWAYS }),
          card("Two?"),
        ],
        { run: "run" },
      ),
    ],
  }),
  "allow",
);

const PAGE = { url: "https://Pages.example:443/a?b#c" };
on("fetches once", may("web_fetch", PAGE, { site: "pages.example" }), "allow");
on("fetches from a site", may("web_fetch", PAGE, { site: "pages.example" }), "always");
on("fetches from everywhere unasked", may("web_fetch", PAGE), "always_any_site");
on("fetches from everywhere against a rule", may("web_fetch", PAGE, { anySite: true }), [
  "always_any_site",
  { before: (world) => rule(world, "strict", "require_approval", "site", "*") },
]);
on("fetches from everywhere", may("web_fetch", PAGE, { anySite: true }), [
  "always_any_site",
  {
    before: (world) =>
      world.owner.query(`DELETE FROM "user_action_approval_rules" WHERE "id" = $1`, [
        world.id("strict"),
      ]),
  },
]);
on("fetches from everywhere again", may("web_fetch", PAGE, { anySite: true }), "always_any_site");
on("fetches from nowhere", may("web_fetch", { url: "file:///etc" }, { anySite: true }), "always");
on("fetches from nothing", may("web_fetch", { url: 5 }), "always");
on("fetches with nothing", may("web_fetch", ["later"]), "always");
on("pays a site", may("paid_request", { url: "https://pay.example/x" }), "always");
on("pays every site", may("paid_request", PAGE, { anySite: true }), "always_any_site");
on("pays nowhere", may("paid_request", {}), "always");

const action = (world, server, path, extra) => ({
  connectionId: world.id(server),
  path,
  connectionName: "Mail",
  ...extra,
});
const batch = (name, actions) =>
  on(
    `runs ${name}`,
    may(
      "batch",
      {},
      {},
      { effect: (_, world) => ({ batchActions: JSON.stringify(of(actions, world)) }) },
    ),
    "always",
  );
batch("tools", ["make_page", "request_secret", "other tool"]);
batch("one tool twice", ["make_page", "make_page"]);
batch("no tools", []);
batch("odd tools", { a: 1 });
batch("tools of its own", (world) => [action(world, "own", "a/b"), "make_page"]);
batch("tools of a revision", (world) => [
  action(world, "shared", "a", { connectionRevision: 3 }),
  action(world, "shared", "b", { connectionRevision: 2 }),
  action(world, "shared", "c"),
  action(world, "own", "d"),
  { more: 1, ...action(world, "shared", "é", { connectionRevision: 3 }) },
]);
batch("tools of an old revision", (world) => [
  action(world, "shared", "a", { connectionRevision: 2 }),
]);
batch("own tools of a revision", (world) => [action(world, "own", "a", { connectionRevision: 1 })]);
batch("tools of nobody", (world) => [action(world, "gone", "a")]);
batch("nameless tools", (world) => [action(world, "own", "")]);
on("runs what is null", may("batch", {}, {}, { effect: { batchActions: "null" } }), "always");

const emails = ["a@people.example", "b@people.example"];
const writes = (extra, more) =>
  may("send_email", { to: emails }, { emailRecipients: emails, ...extra }, more);
on("writes once", writes(), "allow");
on("writes never", writes(), "deny");
on("writes without a mailbox", writes(), "always");
on("writes for good", writes(), "always");
on(
  "writes where nothing is kept",
  writes(),
  ["always", { before: (world) => keeps(world, false) }],
  ["always", { before: (world) => keeps(world, true), name: "once it may" }],
);
on(
  "writes as something else",
  may("make_page", {}, { emailRecipients: emails }),
  "always",
  "deny",
  "allow",
);
on(
  "allows nothing for good",
  may("make_page", {}),
  ["always", { before: (world) => forGood(world, false) }],
  ["always", { before: (world) => forGood(world, true), name: "once it may" }],
);

// Instructions a bot wants to have.
const BEFORE = "One\nTwo\nThree\nFour\n";
const updates = (extra, more, kind = "update_bot") =>
  may(
    kind,
    { instructions: "One\nTwo", z: 1, a: { c: [1, "é"], B: null }, name: "Bot" },
    (id) => ({
      actions: ALLOW,
      detail: "-Three",
      instructionUpdate: {
        botId: id(),
        before: BEFORE,
        after: "One\nTwo",
        reason: "Shorter",
        more: 1,
        ...extra,
      },
    }),
    more,
  );
const written = (instructions, extra) => JSON.stringify({ instructions, ...extra });
on(
  "is taught",
  updates(),
  written("One", { more: 1 }),
  written("x".repeat(20_001)),
  written(5),
  "{",
  "{}",
  "always",
  written("One\nThree\nFive [redacted]\n"),
);
on("is taught as asked", updates(), "allow");
on("is taught nothing", updates(), "deny");
on("is taught emptiness", updates(), written(""));
on("is taught at length", updates(), written("é".repeat(20_000)));
on("is taught for another", updates({ botId: "another" }), "allow", "deny");
on("is taught otherwise", updates({}, {}, "make_page"), "allow");
on(
  "is taught for good",
  (id, world) => {
    const spec = updates()(id, world);
    spec.messages[1][1][0].actions = ALWAYS;
    return spec;
  },
  "always",
  written("Three"),
);
on(
  "is taught from something odd",
  updates({}, { effect: { request: "5" } }),
  written("One"),
  "allow",
);
on("is taught with a NUL", updates(), written("One\u0000\nTwo \u202e"));

// Messages a bot wants to send.
const mail = { kind: "email", to: "a@people.example", subject: "Hello", body: "First" };
const KEYS = { to: "to", subject: "subject", body: "body" };
const { kind: _, ...SENT } = mail;
const sends = (request, values = mail, extra = {}, more) =>
  may(
    "app",
    request,
    { actions: ALLOW, outgoingDraft: { source: "Mail", keys: KEYS, values, ...extra } },
    more,
  );
const draft = (values) => JSON.stringify({ outgoingDraft: values });
const edited = { ...mail, to: "b@people.example", subject: "Hi", body: "Second\u0000" };
const DIRECT = "__rakazoCatalogTool";
on(
  "drafts",
  sends({ ...SENT, more: 1 }),
  "allow",
  "{}",
  draft({ ...mail, more: 1 }),
  draft({ ...mail, to: "nobody" }),
  draft({ ...mail, subject: "", body: " " }),
  draft({ kind: "message", to: "a", body: "b" }),
  JSON.stringify({ outgoingDraft: mail, more: 1 }),
  draft(edited),
);
on("drafts nothing", sends(SENT), "deny");
on("drafts to a list", sends({ ...SENT, to: [mail.to] }), draft(edited));
on("drafts to several", sends({ ...SENT, to: [mail.to, mail.to] }), draft(edited));
on("drafts something else", sends({ ...SENT, body: "Third" }), draft(edited), "deny");
on(
  "drafts without words",
  sends({ to: mail.to, subject: "Hello" }, { ...mail, body: "" }),
  draft({ ...mail, body: "" }),
);
on("drafts words", sends({ to: mail.to, subject: "Hello" }, { ...mail, body: "" }), draft(edited));
const route = { connectionId: "x" };
on("drafts along a route", sends([DIRECT, "direct", { route, args: SENT }]), draft(edited));
on(
  "drafts by a tool",
  sends([DIRECT, "app_execute_tool", { id: "x", arguments: SENT }, route]),
  draft(edited),
);
for (const [index, request] of [
  [DIRECT, "direct", { route, args: SENT }, "more"],
  [DIRECT, "direct", { args: SENT }],
  [DIRECT, "app_execute_tool", { id: "x" }],
  [DIRECT, "app_execute_tool", { arguments: SENT }, 1, 2],
  [DIRECT, "app", { arguments: SENT }],
  ["other", "direct", { route, args: SENT }],
  "text",
  5,
  null,
].entries())
  on(`drafts oddly ${index}`, sends(JSON.stringify(request)), draft(edited), "deny");
const LIST = { items: "tools", action: "action", arguments: "arguments", operation: "send" };
const listed = (...tools) => sends({ tools, more: 1 }, mail, { batch: LIST });
const send = { action: "send", arguments: SENT };
on("drafts in a list", listed({ ...send, more: 1 }), draft(edited));
on("drafts in a longer list", listed(send, send), draft(edited));
on("drafts another action", listed({ ...send, action: "read" }), draft(edited));
on("drafts in no list", listed(), draft(edited));
const post = { kind: "post", replyTo: "1", body: "First" };
const POST = { body: "text", replyTo: "in_reply_to" };
on(
  "drafts a post",
  sends({ text: "First", in_reply_to: "1" }, post, {
    keys: POST,
    replyLink: "https://a.example/1",
  }),
  draft({ ...post, replyTo: "2", body: "Second" }),
);
on(
  "drafts a first post",
  sends({ text: "First" }, { kind: "post", body: "First" }, { keys: POST }),
  draft({ ...post, body: "Second" }),
);
on(
  "drafts a message",
  sends({ to: "#a", body: "First" }, { kind: "message", to: "#a", body: "First" }),
  draft({ kind: "message", to: "#b c", body: "Second" }),
  draft({ kind: "message", to: "#b", body: "Second" }),
);

// Secrets.
const wants = (extra, more, effects = [["asked", "request_secret", "intended"]]) => ({
  ...waiting([HI], card("Key?", { input: "secret", ...extra }), more),
  effects,
});
on(
  "wants a key",
  wants(),
  "x".repeat(16_385),
  { answer: "a", username: "u" },
  " s3cret\u0000 ",
  "Again",
);
on("wants the longest key", wants(), "é".repeat(16_384));
on("wants a key in a routine", wants({}, { trigger: "routine" }), "s3cret");
on("wants a key at first", wants({}, { trigger: "created" }), "s3cret");
on("wants a key in secret", { ...wants(), sealed: ["messages", "runs"] }, "s3cret");
on("wants no key", wants(), { answer: "", dismiss: true }, "s3cret");
on("wants no key in a routine", wants({}, { trigger: "webhook", prompt: "Work" }), {
  answer: "",
  dismiss: true,
});
on(
  "wants a key no longer",
  wants({}, {}, [["asked", "request_secret", "completed"]]),
  { answer: "", dismiss: true },
  "s3cret",
);
on("wants a key for uri", wants({}, { person: "uri" }), "s3cret", ["s3cret", { as: "uri" }]);
on(
  "wants two keys",
  {
    ...wants(),
    messages: [HI, bot([card("One?", { input: "secret" }), card("Two?")], { run: "run" })],
  },
  "s3cret",
  "Again",
);

const code = { oneTimeCode: { origin: "https://codes.example" }, purpose: "otp" };
on(
  "wants a code",
  wants(code),
  "123",
  "1234-",
  "12--34",
  "1234567890123",
  "12é456",
  "----",
  " 12 3-4\n56 ",
);
on("wants a code again", wants(code), [
  "654321",
  { before: (world, at) => secret(world, "old-code", `run-code:${at("run")}`) },
]);
on("wants no code", wants(code), { answer: "", dismiss: true });

const LOGIN = { type: "login" };
const site = (name, origin = `https://${name}.example`) => ({ name, origin, auth: LOGIN });
const login = (name, extra, origin) =>
  wants({ credential: site(name, origin), purpose: "password", ...extra });
const field = (label, value, hidden = false) => ({ label, value, hidden });
const filled = (...fields) => ({ answer: "", fields });
const USER = [field(" Username ", " una "), field("Password", " p ", true)];
on(
  "wants a login",
  login("shop"),
  "password",
  filled(USER[0]),
  filled(USER[1], USER[0]),
  filled(field("username", "una"), USER[1]),
  filled(field("Username", " "), USER[1]),
  { ...filled(...USER), username: "u" },
  { ...filled(...USER), answer: "p" },
  filled(...USER),
);
on("wants a login from older apps", login("older"), { answer: " p ", username: " una " });
on(
  "wants a nameless login",
  login("nameless"),
  { answer: "p", username: " " },
  { answer: "p", username: "u" },
);
on(
  "wants other fields",
  login("bank", { loginFields: ["Customer", "Pin", "Word"] }),
  filled(...USER),
  {
    answer: "p",
    username: "u",
  },
  filled(field("Customer", "1"), field("Pin", "2", true), field("Word", "3", true)),
);
on("wants a login once", login("once"), { ...filled(...USER), remember: false });
on("wants a login once again", login("again"), [
  { answer: "p", username: "u", remember: false },
  { before: (world, at) => secret(world, "old-login", `run-login:${at("run")}:again`) },
]);
on("wants a login for good after once", login("after"), [
  filled(...USER),
  { before: (world, at) => secret(world, "older-login", `run-login:${at("run")}:after`) },
]);
on("wants no login", login("unwanted"), { answer: "", dismiss: true });
on("wants a kept login", login("kept"), filled(...USER));
on("wants a kept login elsewhere", login("moved", {}, "https://new.example"), filled(...USER));
const replaces = (name) => (_id, world) => ({
  ...login(
    name,
    { replaces: { id: world.id(`item-${name}`), origin: `https://${name}.example` } },
    "https://new.example",
  ),
});
on("wants to move a login", replaces("carried"), filled(...USER));
on(
  "wants to move another login",
  (_id, world) =>
    login("still", { replaces: { id: world.id("item-kept"), origin: "" } }, "https://new.example"),
  filled(...USER),
);
on(
  "wants to move a login to an open site",
  (_id, world) =>
    login(
      "open",
      { replaces: { id: world.id("item-open"), origin: "https://open.example" } },
      "http://192.168.1.5",
    ),
  filled(...USER),
);
on("wants to move a blocked login", replaces("blocked"), filled(...USER));
on(
  "wants to move a key",
  (_id, world) =>
    wants({
      credential: { name: "token", origin: "https://new.example", auth: { type: "bearer" } },
      replaces: { id: world.id("item-token"), origin: "https://token.example" },
    }),
  "t0ken",
);
on("wants a blocked login", login("shut"), filled(...USER), {
  ...filled(...USER),
  remember: false,
});
on("wants a login of others", login("others"), filled(...USER));
on("wants its own login", login("chosen"), filled(...USER));
const key = (name, auth, origin = `https://${name}.example`) =>
  wants({ credential: { name, origin, auth } });
on(
  "wants a token",
  key("token2", { type: "bearer" }),
  { answer: "a b", remember: false, username: "u" },
  "a\nb",
  "t0ken",
);
on("wants a header", key("header", { type: "header", name: "X-Api-Key" }), "t0ken");
on("wants a command", key("tool-key", { type: "command" }, ""), "t0ken");
on(
  "wants a card",
  key("visa", { type: "card" }, ""),
  "4242",
  JSON.stringify({ number: "4242424242424242", expMonth: 8, expYear: 2099 }),
);
on("wants what is held", login("held"), [
  filled(...USER),
  { before: (world) => item(world, "held", { policy: "off" }) },
]);

const {
  part,
  seed: add,
  step,
} = chats({
  space: SPACE,
  owner: "una",
  all: Object.fromEntries(Object.entries(CASES).map(([name, { spec }]) => [name, spec])),
});

const rule = (world, name, effect, matchKind, matchValue) =>
  world.insert("user_action_approval_rules", {
    id: world.id(name),
    userId: world.id("una"),
    effect,
    matchKind,
    matchValue,
  });
const forGood = (world, allowed) =>
  world.owner.query(`UPDATE "organization" SET "allowPermanentApprovals" = $2 WHERE "id" = $1`, [
    world.id("answers-org"),
    allowed,
  ]);
const keeps = (world, allowed) =>
  world.owner.query(`UPDATE "user" SET "botEmailOwnerApprovals" = $2 WHERE "id" = $1`, [
    world.id("una"),
    allowed,
  ]);
const secret = (world, name, kind) =>
  world.insert("secrets", {
    id: world.id(name),
    userId: world.id("una"),
    spaceId: world.id(SPACE),
    kind,
    ciphertext: stored("old", world.id(name)),
    createdAt: ago(1),
  });
const KEPT = {
  fields: [field("Username", "old"), field("Password", "old", true)],
  otp: "JBSWY3DPEHPK3PXP",
};
const item = (world, name, extra = {}) =>
  world.insert("vault_credentials", {
    id: world.id(`item-${name}`),
    userId: world.id("una"),
    name,
    origin: `https://${name}.example`,
    auth: LOGIN,
    ciphertext: stored(JSON.stringify(KEPT), world.id(`item-${name}`)),
    alsoOn: ["https://also.example"],
    codesStoppedAt: ago(2),
    note: "Mine",
    createdAt: ago(5),
    updatedAt: ago(4),
    ...extra,
  });

export async function seed(world) {
  await world.person("una", { botEmailOwnerApprovals: true });
  for (const person of ["uri", "ugo"]) await world.person(person);
  await world.organization("answers-org", { una: "owner", uri: "member", ugo: "member" });
  await world.space(SPACE, "answers-org", ["una", "uri"], { isDefault: true });
  for (const person of ["una", "uri", "ugo"]) await world.session(person, person, "answers-org");
  const sealed = await add(world);
  world.seal(sealed);

  await rule(world, "denied", "deny", "tool", "denied_tool");
  const server = (name, of) =>
    world.insert("mcp_servers", {
      id: world.id(name),
      slug: name,
      name,
      transport: "http",
      updatedAt: ago(1),
      ...of,
    });
  await server("own", { spaceId: world.id(SPACE), userId: world.id("una") });
  await server("shared", { organizationId: world.id("answers-org"), revision: 3 });
  for (const [index, name] of ["writes for good", "writes where nothing is kept"].entries())
    await world.insert("bot_email_addresses", {
      name: world.id(`answers-${index}`),
      botId: part(world, name),
      allowedRecipients: ["b@people.example", "c@people.example"],
    });

  for (const name of ["kept", "moved", "carried", "still", "open"]) await item(world, name);
  await item(world, "blocked", { policy: "off" });
  await item(world, "shut", { policy: "off" });
  await item(world, "token", {
    auth: { type: "bearer" },
    ciphertext: stored("t", world.id("item-token")),
  });
  for (const name of ["others", "chosen"]) {
    await item(world, name);
    const by = {
      credentialId: world.id(`item-${name}`),
      userId: world.id("una"),
      spaceId: world.id(SPACE),
    };
    await world.insert("vault_credential_limits", { id: world.id(`limit-${name}`), ...by });
    await world.insert("vault_credential_bots", {
      id: world.id(`chosen-${name}`),
      botId: part(world, name === "chosen" ? "wants its own login" : "wants a login"),
      ...by,
    });
  }

  await world.bot("answers-external", "una", SPACE);
  await world.insert("external_conversations", {
    id: world.id("answers-external"),
    provider: "slack",
    workspaceId: world.id("answers-work"),
    externalKey: world.id("answers-external"),
    conversationId: "channel",
    displayName: "#plans",
    spaceId: world.id(SPACE),
    botId: world.id("answers-external"),
    userId: world.id("una"),
    updatedAt: ago(2),
  });
  await world.insert("threads", {
    id: world.id("answers-external-chat"),
    spaceId: world.id(SPACE),
    userId: world.id("una"),
    externalConversationId: world.id("answers-external"),
  });
  for (const [seq, [name, block]] of Object.entries({
    asks: card("Which?"),
    wants: card("Key?", { input: "secret" }),
  }).entries()) {
    const run = `answers-external-${name}`;
    await world.run(run, "answers-external", "answers-external-chat", "una", {
      spaceId: world.id(SPACE),
      status: "waiting_input",
    });
    await world.insert("messages", {
      id: world.id(`${run}-card`),
      threadId: world.id("answers-external-chat"),
      seq,
      role: "bot",
      botId: world.id("answers-external"),
      runId: world.id(run),
      blocks: JSON.stringify([block]),
    });
  }
  await world.owner.query(`UPDATE "threads" SET "nextMessageSeq" = 2 WHERE "id" = $1`, [
    world.id("answers-external-chat"),
  ]);
}

const answers = Object.entries(CASES).flatMap(([name, { answers }]) =>
  answers.map((answer) => {
    const [given, { card = 1, run = "run", chat = name, before, ...extra } = {}] = [answer].flat();
    const at = (world) => (id) => part(world, chat, id);
    const input = (world) => {
      const it = of(given, world, at(world));
      return {
        runId: part(world, chat, run),
        messageId: part(world, chat, card),
        ...(typeof it === "string" ? { answer: it } : it),
      };
    };
    return step("threads/answer", name, input, {
      name: (typeof given === "function" ? "as seen" : JSON.stringify(given)).slice(0, 60),
      ...(before && { before: (world) => before(world, at(world)) }),
      ...extra,
    });
  }),
);
const outside = (name, given, extra = {}) => ({
  call: "externalConversations/answer",
  as: "una",
  input: (world) => ({
    externalConversationId: world.id("answers-external"),
    runId: world.id(`answers-external-${name}`),
    messageId: world.id(`answers-external-${name}-card`),
    ...given,
  }),
  ...extra,
});

export const steps = [
  ...answers,
  outside("asks", { answer: "This" }, { as: "uri" }),
  outside("asks", { answer: "This", externalConversationId: "gone" }),
  outside("asks", { answer: { selectedIds: ["a"] } }),
  outside("asks", { answer: "This" }),
  outside("asks", { answer: "This" }),
  outside("wants", { answer: "s3cret" }),
  {
    call: "vault/list",
    as: "una",
    input: {},
    async before(world) {
      const { rows } = await world.owner.query(
        `SELECT "id", "kind" AS name, "ciphertext" FROM "secrets" WHERE "userId" = $1 UNION ALL
         SELECT "id", "name", "ciphertext" FROM "vault_credentials" WHERE "userId" = $1 ORDER BY 2, 3`,
        [world.id("una")],
      );
      world.saved.values = rows.map(({ id, name, ciphertext }) => [name, opened(ciphertext, id)]);
    },
  },
];

export const tables = [
  "runs",
  "tasks",
  "external_effects",
  "secrets",
  "vault_credentials",
  "vault_credential_bots",
  "user_action_approval_rules",
  "audit_events",
  "security_events",
];
export const queries = {
  ...shared,
  addresses: `SELECT to_jsonb(address) AS row FROM "bot_email_addresses" AS address WHERE address."name" LIKE $1`,
};
export const requests = (world) => [
  world.open("message", "blocks"),
  world.open("event", "payload"),
  world.open("task", "prompt"),
  world.saved.values.sort(),
];
