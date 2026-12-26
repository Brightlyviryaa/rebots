// Answering the cards on which bots ask for a tool server.
import { text } from "../../blocks.mjs";
import * as shared from "../../chats.mjs";
import {
  allows,
  assign,
  install,
  ofOrganization,
  policy,
  restricted,
  server,
  within,
} from "../../integrations.mjs";
import { ago } from "../../world.mjs";

const { bot, chats, run, said } = shared;
const json = (value) => JSON.stringify(value);
const card = (world, name, status = "pending", extra = {}) => ({
  ...{ kind: "mcp_approval", serverId: world.id(name), serverName: name, status },
  ...{ transport: "streamable_http", ...extra },
});
const HI = said("ann", text("Hi"));
const BYE = said("bob", text("Hi"));
/** Cards of a run that `ann`'s message started, each on a message of its own. */
const asked =
  (cards, { columns, ...more } = {}) =>
  (_, world) => ({
    messages: [
      HI,
      ...cards.map((one) =>
        bot(
          [one].flat().map((it) => it(world)),
          { run: "run", ...columns },
        ),
      ),
    ],
    runs: { run: run("completed", { source: 0 }) },
    ...more,
  });
const docs = (status, extra) => (world) => card(world, "docs", status, extra);
const other = (status) => (world) => card(world, "other", status);
const lost = () => "lost";
const lately = () => ({ kind: "later", x: 1 });

const ALL = {
  once: asked([docs()]),
  twice: asked([docs(), docs()]),
  "with others": asked([[lost, docs(), lately, other(), docs("dismissed")]]),
  secret: asked([[docs(), other()]], { sealed: ["messages", "runs"] }),
  connected: asked([docs("connected")]),
  "connected and open": asked([docs("connected"), docs()]),
  dismissed: asked([docs("dismissed")]),
  "dismissed and open": asked([docs("dismissed"), docs()]),
  "dismissed and connected": asked([docs("dismissed"), docs("connected")]),
  "without status": asked([docs(undefined)]),
  nothing: { messages: [HI] },
  "in settings": asked([docs(), docs("dismissed"), docs("connected")]),
  "dismissed in settings": asked([docs(), docs("dismissed"), docs("connected")]),
  "of nobody": asked([docs()], { columns: { botId: null } }),
  "without a run": (_, world) => ({ messages: [HI, bot(card(world, "docs"))] }),
  "of bob": (_, world) => ({
    messages: [BYE, bot(card(world, "docs"), { run: "run" })],
    runs: { run: run("completed", { source: 0, person: "bob" }) },
  }),
  "of both": (_, world) => ({
    messages: [
      BYE,
      bot(card(world, "docs"), { run: "bobs" }),
      bot(card(world, "docs"), { run: "anns" }),
    ],
    runs: { bobs: run("completed", { source: 0, person: "bob" }), anns: run("completed") },
  }),
  "of bob and unreadable": (_, world) => ({
    messages: [BYE, bot([card(world, "other"), "lost"], { run: "run" })],
    runs: { run: run("completed", { source: 0, person: "bob" }) },
  }),
  "of bob and dismissed": (_, world) => ({
    messages: [
      BYE,
      bot(card(world, "docs"), { run: "bobs" }),
      bot(card(world, "docs", "dismissed"), { run: "anns" }),
    ],
    runs: { bobs: run("completed", { source: 0, person: "bob" }), anns: run("completed") },
  }),
  busy: (_, world) => ({
    messages: [HI, bot(card(world, "docs"), { run: "run" })],
    runs: { run: run("running", { source: 0 }) },
  }),
  "busy apart": (_, world) => ({
    messages: [HI, bot(card(world, "docs"), { run: "run" })],
    runs: {
      run: run("completed", { source: 0 }),
      aside: run("running", { trigger: "routine", routine: false }),
    },
  }),
  many: (_, world) => ({
    messages: Array.from({ length: 230 }, (_, at) =>
      bot(at % 3 ? card(world, "docs") : text("More")),
    ),
  }),
  private: asked([docs()], { owner: { conversationMode: "private" }, member: "bob" }),
  hidden: asked([docs()], { owner: { access: "selected" } }),
  archived: asked([docs()], { owner: { archivedAt: ago(1) } }),
  assigned: asked([docs()]),
  shared: asked([(world) => card(world, "shared")]),
  off: asked([(world) => card(world, "off")]),
  limited: asked([docs()]),
  "of plugin": asked([(world) => card(world, "of plugin")]),
  group: (_, world) => ({
    group: ["once", "twice", "archived"],
    messages: [
      HI,
      bot(card(world, "docs"), { run: "one" }),
      bot(card(world, "docs"), { run: "two", of: "twice" }),
      bot(card(world, "docs"), { of: "nothing" }),
      bot(card(world, "docs"), { botId: null }),
      bot(card(world, "docs"), { of: "archived" }),
    ],
    runs: {
      one: run("completed", { source: 0 }),
      two: run("completed", { source: 0, of: "twice" }),
    },
  }),
  "archived group": (_, world) => ({
    group: ["once", "twice"],
    owner: { archivedAt: ago(1) },
    messages: [HI, bot(card(world, "docs"))],
  }),
  "other group": (_, world) => ({
    group: ["busy"],
    messages: [HI, bot(card(world, "docs")), bot(card(world, "docs"), { of: "in settings" })],
  }),
};
const home = chats({ space: "home", owner: "ann", all: ALL });

export async function seed(world) {
  await install(world, "plugin", { kind: "plugin" });
  await server(world, "docs");
  await server(world, "other");
  await server(world, "off", { enabled: false });
  await server(world, "of plugin", { installId: world.id("plugin") });
  await server(world, "shared", ofOrganization(world));
  await server(world, "bobs", { userId: world.id("bob") });
  const sealed = await home.seed(world);
  await assign(world, home.named("assigned"), "docs", { allowAllTools: false });
  await world.seal(sealed);
}

/**
 * Answers for the bot of a chat. `at` is the message of the card, and `chat` the chat it is in: its
 * bot's own, unless it is `null` or another's.
 */
const step = (kind, name, at, { as = "ann", of = "docs", chat = name, input, ...extra } = {}) => ({
  call: `mcp/assignments/${kind}`,
  name: [kind, name, at, as, of, chat === name ? "" : chat, json(input), extra.name].join(" "),
  as,
  input: (world) => ({
    ...{ botId: home.part(world, name), serverId: world.id(of) },
    ...(chat !== null && { threadId: home.part(world, chat, "chat") }),
    ...(at !== undefined && { messageId: home.part(world, chat ?? name, at) }),
    ...input,
  }),
  ...Object.fromEntries(Object.entries(extra).filter(([key]) => key !== "name")),
});
const approve = (...of) => step("approve", ...of);
const dismiss = (...of) => step("dismiss", ...of);
const refused = (name, before, more) => approve("limited", 1, { name, before, ...more });

export const steps = [
  approve("once", 1),
  approve("once", 1, { name: "again" }),
  dismiss("once", 1, { name: "too late" }),
  approve("twice", 1),
  approve("with others", 1),
  approve("with others", 1, { of: "other" }),
  approve("secret", 1),
  dismiss("secret", 1, { of: "other" }),
  ...["connected", "connected and open", "dismissed", "dismissed and open"].flatMap((name) => [
    approve(name, 1),
    dismiss(name, 1),
  ]),
  approve("dismissed and open", 2),
  approve("dismissed and connected", 1),
  approve("dismissed and connected"),
  dismiss("dismissed and connected"),
  approve("without status", 1),
  approve("nothing"),
  approve("nothing", 0),
  approve("nothing", undefined, { input: { messageId: "missing" } }),
  dismiss("nothing"),
  approve("in settings", undefined, { chat: null }),
  dismiss("dismissed in settings", undefined, { chat: null }),
  approve("dismissed in settings", undefined, { chat: null }),
  approve("of nobody", 1),
  approve("without a run", 1),
  approve("of bob", 1),
  approve("of bob"),
  dismiss("of bob"),
  approve("of bob", undefined, { chat: null }),
  dismiss("of bob", 1, { as: "bob" }),
  approve("of both"),
  approve("of both", 1),
  approve("of bob and unreadable", 1),
  dismiss("of bob and unreadable"),
  approve("of bob and dismissed"),
  approve("busy", 1),
  approve("busy apart", 1),
  approve("many", 229),
  dismiss("many", 1),
  approve("private", 1),
  approve("private", 1, { as: "bob" }),
  approve("private", undefined, { as: "bob", input: { threadId: "missing" } }),
  approve("hidden", 1, { as: "bob" }),
  dismiss("hidden", 1, { as: "bob" }),
  approve("hidden", 1),
  approve("archived", 1),
  dismiss("archived", 1),
  approve("assigned", 1),
  approve("shared", 1, { of: "shared", as: "bob" }),
  dismiss("shared", 1, { of: "shared", as: "bob" }),
  approve("shared", 1, { of: "shared" }),
  approve("off", 1, { of: "off" }),
  dismiss("off", 1, { of: "off" }),
  approve("once", undefined, { of: "bobs", chat: null }),
  dismiss("once", undefined, { of: "bobs", chat: null }),
  approve("once", undefined, { of: "missing" }),
  approve("once", 1, { headers: within("paused"), name: "elsewhere" }),
  approve("once", 1, { chat: "twice" }),
  dismiss("once", 1, { chat: "twice" }),

  approve("once", 1, { chat: "group" }),
  approve("twice", 1, { chat: "group" }),
  approve("twice", 2, { chat: "group" }),
  approve("nothing", 3, { chat: "group" }),
  dismiss("once", 4, { chat: "group" }),
  approve("archived", 5, { chat: "group" }),
  dismiss("hidden", undefined, { chat: "group" }),
  approve("once", 1, { chat: "archived group" }),
  approve("busy", undefined, { chat: null }),
  approve("in settings", 2, { chat: "other group" }),

  refused("no servers", restricted()),
  refused("another allowed", restricted(["mcp", "other"], ["capability", "docs"])),
  refused("as a member", restricted(), { as: "bob" }),
  refused("only shared", async (world) => {
    await policy()(world);
    await allows(false, true, true)(world);
  }),
  approve("shared", undefined, { of: "shared", chat: null, name: "of the organization" }),
  approve("of plugin", 1, { of: "of plugin", name: "no servers of their own" }),
  approve("of plugin", 1, {
    of: "of plugin",
    name: "no plugins",
    before: allows(true, false, true),
  }),
  approve("of plugin", 1, {
    ...{ of: "of plugin", name: "the plugin allowed" },
    before: async (world) => {
      await allows(true, true, true)(world);
      await restricted(["capability", "plugin"])(world);
    },
  }),
];
export const tables = [...shared.tables, "bot_mcp_servers", "mcp_servers"];
export const { queries, requests } = shared;
