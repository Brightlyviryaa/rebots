import { ask, text } from "../../blocks.mjs";
import { ago } from "../../world.mjs";

const policy = (extra = {}) => ({
  teamChatAmbientEnabled: null,
  teamChatRules: null,
  automatedSenderPolicies: {},
  ...extra,
});
const RULED = policy({
  teamChatAmbientEnabled: true,
  teamChatRules: "Only when asked",
  automatedSenderPolicies: {
    U1: { name: "One", mode: "ignore" },
    U2: { name: "Two", mode: "rollup", rollupHours: 4 },
  },
});

export async function seed(world) {
  const id = (name) => world.id(name);
  const insert = (table, row) => world.insert(table, row);
  await world.bot("external-one", "ann", "home", { name: "Zed" });
  await world.bot("external-two", "ann", "home", { name: "Ada" });
  await world.bot("external-old", "ann", "home", { archivedAt: ago(1) });
  await world.bot("external-bobs", "bob");
  await world.bot("external-away", "ann", "away");
  for (const [name, person, workspace] of [
    ["ann", "ann", "W1"],
    ["bob", "bob", "W2"],
  ])
    await insert("messaging_installations", {
      id: id(`external-${name}`),
      provider: "slack",
      workspaceId: id(workspace),
      workspaceName: "Work",
      spaceId: id("home"),
      userId: id(person),
      botId: id(person === "ann" ? "external-one" : "external-bobs"),
      ciphertext: "x",
      updatedAt: ago(2),
    });
  for (const [name, extra] of Object.entries({
    channel: { displayName: "#plans" },
    ruled: { ...RULED, automatedSenderPolicies: JSON.stringify(RULED.automatedSenderPolicies) },
    unnamed: { displayName: null },
    elsewhere: { workspaceId: id("W3") },
    keyless: { externalKey: "deployment:C1" },
    telegram: { provider: "telegram" },
    bobs: { userId: id("bob"), botId: id("external-bobs"), workspaceId: id("W2") },
    threadless: { thread: false },
  })) {
    const { thread = true, ...columns } = extra;
    await insert("external_conversations", {
      id: id(`external-${name}`),
      provider: "slack",
      workspaceId: id("W1"),
      externalKey: `${id("external-ann")}:${name}`,
      conversationId: name,
      displayName: name,
      spaceId: id("home"),
      botId: id("external-one"),
      userId: id("ann"),
      updatedAt: ago(2),
      ...columns,
    });
    if (thread)
      await insert("threads", {
        id: id(`external-${name}-chat`),
        spaceId: id("home"),
        externalConversationId: id(`external-${name}`),
        userId: columns.userId ?? id("ann"),
      });
  }
  await world.thread("external-helper-chat", "external-one");
  const say = (name, seq, blocks, extra = {}) =>
    insert("messages", {
      id: id(`external-${name}`),
      threadId: id("external-channel-chat"),
      seq,
      role: "bot",
      botId: id("external-one"),
      blocks: JSON.stringify(blocks),
      ...extra,
    });
  await say("start", 0, [text("Go")], { role: "user", botId: null });
  for (const [index, [name, chat, extra]] of [
    ["waits", "external-channel-chat", { status: "waiting_input" }],
    ["runs", "external-channel-chat", { status: "running" }],
    ["helps", "external-helper-chat", { status: "waiting_input", trigger: "helper" }],
    ["lost", "external-helper-chat", { status: "waiting_input", trigger: "helper", lost: true }],
    ["other", "external-helper-chat", { status: "waiting_input" }],
  ].entries()) {
    const { lost, ...columns } = extra;
    await world.run(`external-${name}`, "external-one", chat, "ann", {
      sourceMessageId: lost ? null : id("external-start"),
      ...columns,
    });
    await say(`${name}-ask`, 1 + index, [text("Which?"), ask(`From ${name}`)], {
      runId: id(`external-${name}`),
    });
  }
  const by = { runId: id("external-waits") };
  await say("done", 20, [ask("Before", { status: "answered", answer: "x" })], by);
  await say("both", 21, [ask("Before", { status: "answered" }), ask("Now")], by);
  await say("words", 22, [text("Waiting for you")], by);
  await say("theirs", 23, [ask("As a person?")], { ...by, role: "user" });
  await say("odd", 24, [ask("Odd"), { no: "kind" }], by);
  await world.seal([["message", "external-both", ["blocks"]]]);
}

const on = (call, name, as = "ann", input = () => ({})) => ({
  call: `externalConversations/${call}`,
  as,
  input: (world) => ({ externalConversationId: world.id(`external-${name}`), ...input(world) }),
});
const update = (name, change, as) => on("updatePolicy", name, as, () => change);
const move = (name, bot, extra = {}) =>
  on("updatePolicy", name, "ann", (world) => ({ ...policy(extra), botId: world.id(bot) }));

const ALL = ["channel", "ruled", "unnamed", "elsewhere", "keyless", "telegram", "bobs"];
export const steps = [
  ...[...ALL, "threadless", "missing"].flatMap((name) => [
    on("asks", name),
    on("botChoices", name),
    on("asks", name, "bob"),
    on("botChoices", name, "bob"),
  ]),
  update("channel", RULED),
  update("channel", policy(), "bob"),
  update("channel", { ...policy({ teamChatRules: "New\u0000 rules" }), previousPolicy: RULED }),
  update("channel", { ...policy(), previousPolicy: RULED }),
  update("channel", { ...policy(), previousPolicy: policy({ teamChatRules: "New rules" }) }),
  update("missing", { ...policy(), previousPolicy: policy() }),
  update("missing", policy()),
  update("ruled", {
    ...policy({ automatedSenderPolicies: { " U3 ": { name: " Three ", mode: "user" } } }),
    previousPolicy: {
      ...RULED,
      automatedSenderPolicies: {
        U2: { rollupHours: 4, mode: "rollup", name: "Two" },
        U1: { name: "One", mode: "ignore" },
      },
    },
  }),
  update("ruled", policy({ automatedSenderPolicies: { U3: { name: "Three", mode: "rollup" } } })),
  update("ruled", policy({ teamChatRules: "x".repeat(20_000) })),
  move("channel", "external-two"),
  move("channel", "external-old"),
  move("channel", "external-bobs"),
  move("channel", "external-away"),
  move("keyless", "external-two"),
  on("botChoices", "channel"),
  { ...on("asks", "channel"), as: "cat" },
];

export const tables = ["external_conversations", "threads"];
