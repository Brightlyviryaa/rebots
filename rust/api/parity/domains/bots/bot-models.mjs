// The model a bot runs instead of its members' own, and the runs that waited for another one.
import { ago } from "../../world.mjs";
import { cli, connect, key, oauth, server } from "../models/models.mjs";

const CONNECTIONS = [
  ["openai", "sk-0", { model: "gpt-5.2" }],
  ["openai", "sk-1", { model: "own-model" }],
  ["openai", key({ models: { "gpt-5.2": { maxTokens: 5 } } })],
  ["openai-codex", oauth(), { model: "gpt-6-luna" }],
  ["openai-codex", oauth({ reconnectRequired: true }), { model: "gpt-6-sol" }],
  ["openai-compatible", server({ enabledModelIds: ["a", "b"], reasoning: true }), { model: "a" }],
  [
    "openai-compatible",
    server({ enabledModelIds: ["c"], listedModels: { c: { thinkingLevels: ["low"] } } }),
    { model: "c" },
  ],
  ["claude-code", cli({ enabledModelIds: ["m"], modelThinkingLevels: { m: ["low"] } })],
  ["mistral", false, { model: "mistral-large-latest" }],
  ["groq", null],
  ["anthropic", oauth({}, { refreshExpires: Date.now() + 9e8 })],
];
const LEVELS = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

export async function seed(world) {
  for (const person of ["picker", "second", "bare"]) await world.person(person);
  await world.organization("firm", { picker: "owner", second: "member", bare: "member" });
  await world.space("work", "firm", ["picker", "second", "bare"], { isDefault: true });
  await world.space("locked", "firm", ["picker"]);
  await world.space("unlocked", "firm", ["picker"]);
  for (const person of ["picker", "second", "bare"]) await world.session(person, person, "firm");
  for (const [index, connection] of CONNECTIONS.entries())
    await connect(world, "picker", connection, index);
  await connect(world, "second", ["openai", "sk-second", { model: "gpt-5.2" }], 0);
  await world.insert("space_policies", {
    spaceId: world.id("locked"),
    modelProvider: "openai",
    modelId: "gpt-5.2",
    updatedAt: ago(1),
  });
  const bot = async (name, extra = {}, space = "work") => {
    await world.bot(name, "picker", space, extra);
    await world.thread(`chat-${name}`, name, {
      spaceId: world.id(space),
      userId: world.id("picker"),
    });
  };
  const pin = (modelProvider, modelId, index, thinkingLevel) => ({
    modelProvider,
    modelId,
    ...(index === undefined ? {} : { modelCredentialId: world.id(`picker-connection-${index}`) }),
    ...(thinkingLevel ? { thinkingLevel } : {}),
  });
  await bot("free");
  await bot("pinned", pin("openai", "gpt-5.2", 0, "high"));
  await bot("stale", pin("openai", "gone-model", 1, "max"));
  await bot("homed", pin("openai-compatible", "c", 6));
  await bot("shared", pin("openai", "gpt-5.2", 0));
  await bot("half", { modelProvider: "openai" });
  await bot("in-locked", pin("openai", "gpt-5.2"), "locked");
  await bot("free-locked", {}, "locked");
  await bot("waiting");
  await world.owner.query(`UPDATE "bots" SET "access" = 'space' WHERE "id" = $1`, [
    world.id("shared"),
  ]);
  const wait = (name, person, extra) =>
    world.run(`run-${name}`, "waiting", "chat-waiting", person, {
      ...{ spaceId: world.id("work"), status: "queued", checkpoint: "quota", wakeAt: ago(-1) },
      ...extra,
    });
  await wait("quota", "picker");
  await wait("quota-too", "picker", { wakeAt: null });
  await wait("pinned", "picker", { modelPinned: true });
  await wait("other", "second");
  await wait("failed", "picker", { status: "failed" });
  await wait("queued", "picker", { checkpoint: null, wakeAt: null });
}

const set = (as, bot, input, space = "work") => ({
  call: "bots/update",
  name: `${as} ${bot} ${JSON.stringify(input)}`,
  as,
  headers: (world) => ({ "x-rakazo-space-id": world.id(space) }),
  input: (world) => {
    const { on, ...rest } = input;
    const pin = on === undefined || on === null ? on : world.id(`picker-connection-${on}`);
    return {
      botId: world.id(bot),
      ...rest,
      ...(on === undefined ? {} : { modelCredentialId: pin }),
    };
  },
});
// The TypeScript API chooses the connection of a model server twice.
const rereads = (step) => ({ ...step, rereads: true });
const model = (modelProvider, modelId, extra = {}) => ({ modelProvider, modelId, ...extra });

export const steps = [
  // Each connection, picked and not.
  ...[
    model("openai", "gpt-5.2"),
    model("openai", "gpt-5.2", { on: 1 }),
    model("openai", "gpt-5.2", { on: 3 }),
    model("openai", "gpt-5.2", { on: 99 }),
    model("openai", "own-model"),
    model("openai", "own-model", { on: 1 }),
    model("openai", "no-such-model"),
    model(" openai ", " gpt-5.2 "),
    model("openai-codex", "gpt-6-luna"),
    model("openai-codex", "gpt-6-sol", { on: 4 }),
    model("openai-codex", "gpt-6-luna", { on: 4 }),
    model("openai-codex", "gpt-5.2-pro"),
    model("openai-codex", "no-such-model"),
    model("openai-compatible", "a"),
    model("openai-compatible", "b", { on: 5 }),
    model("openai-compatible", "c"),
    model("openai-compatible", "c", { on: 5 }),
    model("openai-compatible", "z"),
    model("claude-code", "m"),
    model("mistral", "mistral-large-latest"),
    model("groq", "openai/gpt-oss-20b"),
    model("anthropic", "claude-opus-5"),
    model("anthropic", "no-such-model"),
    model("xai", "grok-4"),
    model("nowhere", "x"),
    model("scripted", "scripted"),
    model("openai", null),
    model(null, "gpt-5.2"),
    model(null, null),
    model(null, null, { on: 0 }),
    model("openai", "gpt-5.2", { on: null }),
    { modelProvider: "openai" },
    { on: 0 },
    { on: null },
  ].map((input) => rereads(set("picker", "free", input))),
  // The bot keeps what it has.
  set("picker", "stale", { name: "Stale" }),
  set("picker", "stale", { thinkingLevel: "max" }),
  set("picker", "stale", model("openai", "gone-model", { thinkingLevel: "max" })),
  set("picker", "stale", model("openai", "gone-model", { on: 1 })),
  set("picker", "stale", model("openai", "gone-model", { on: 0 })),
  set("picker", "stale", { on: null }),
  set("picker", "half", { thinkingLevel: "low" }),
  set("picker", "half", { name: "Half" }),
  // How much it thinks.
  ...["free", "pinned", "homed", "stale"].flatMap((bot) =>
    [...LEVELS, null].map((thinkingLevel) => set("picker", bot, { thinkingLevel })),
  ),
  ...["low", "max", null].flatMap((thinkingLevel) => [
    set("picker", "free", model("openai", "gpt-5.2", { thinkingLevel })),
    set("picker", "free", model("openai-compatible", "c", { on: 6, thinkingLevel })),
    set("picker", "free", model(null, null, { thinkingLevel })),
  ]),
  set("bare", "free", { thinkingLevel: "high" }),
  set("bare", "free", { thinkingLevel: "odd" }),
  // Someone else's connections.
  set("second", "shared", model("openai", "gpt-5.2", { on: 0 })),
  set("second", "shared", { thinkingLevel: "high" }),
  set("second", "shared", model("openai", "gpt-5.2", { on: 1 })),
  set("second", "shared", model("openai-codex", "gpt-6-luna")),
  set("second", "shared", model("openai", "gpt-5.2-pro")),
  set("bare", "shared", { on: null }),
  set("bare", "shared", model("openai", "gpt-5.2")),
  // Only while it is what they saw.
  set("picker", "pinned", {
    ...model("openai", "gpt-5.2-pro"),
    expectedSettings: { modelId: "gpt-5.2", modelProvider: "openai" },
  }),
  set("picker", "pinned", {
    ...model("openai", "gpt-5.2"),
    expectedSettings: { modelId: "gpt-5.2", thinkingLevel: null },
  }),
  set("picker", "pinned", { thinkingLevel: null, expectedSettings: { thinkingLevel: "low" } }),
  // Where the Space's owner chose the model.
  set("picker", "in-locked", model("openai", "gpt-5.2-pro"), "locked"),
  set("picker", "in-locked", model("openai", "gpt-5.2", { on: 0 }), "locked"),
  set("picker", "in-locked", model("nowhere", "x"), "locked"),
  set("picker", "in-locked", { thinkingLevel: "high" }, "locked"),
  set("picker", "in-locked", { thinkingLevel: "minimal" }, "locked"),
  set("picker", "in-locked", model(null, null), "locked"),
  set("picker", "free-locked", model("openai", "gpt-5.2"), "locked"),
  set("picker", "free-locked", { name: "Locked", thinkingLevel: "low" }, "locked"),
  // Runs that waited.
  set("picker", "waiting", { thinkingLevel: "low" }),
  set("picker", "waiting", model("openai", "gpt-5.2")),
];
export const tables = ["bots", "runs"];
