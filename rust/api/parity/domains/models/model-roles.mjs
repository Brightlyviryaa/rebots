// Which models a member picks for each purpose.
import { ago } from "../../world.mjs";
import { call, choice, cli, connect, key, oauth, saved, server, within } from "./models.mjs";

const PEOPLE = {
  // Several connections to some providers, which can differ in what they run.
  ann1: [
    ["openai", "sk-0", { model: "gpt-5.2" }],
    ["openai", "sk-1"],
    ["openai-codex", oauth(), { model: "gpt-6-luna" }],
    ["openai-codex", oauth(), { model: "gpt-6.3-astra" }],
    ["openai-codex", key(), { model: "gpt-5.3-codex-spark" }],
    ["groq", "gsk"],
    ["anthropic", "sk-ant"],
    [
      "openai-compatible",
      server({
        enabledModelIds: ["a", "b", "see"],
        visionModelIds: ["see"],
        listedModels: { a: { thinkingLevels: ["low"], images: false }, b: { images: false } },
        models: { see: { images: true } },
      }),
      { model: "a" },
    ],
    ["openai-compatible", server({ enabledModelIds: ["c"], reasoning: false }), { model: "c" }],
    ["openrouter", "sk-or"],
  ],
  // One of each.
  one1: [["groq", "gsk", { model: "live-model" }]],
  codex1: [["openai-codex", oauth({ models: { "gpt-new": { images: true } } })]],
  spark1: [["openai-codex", key()]],
  gone1: [["openai-codex", oauth({ reconnectRequired: true })]],
  home1: [
    ["openai-compatible", server({ baseUrl: "http://10.0.0.1/v1" }), { model: "x" }],
    ["openai-compatible", server({ baseUrl: "http://models.example.com/v1", apiKey: "k" })],
  ],
  tool1: [
    [
      "antigravity-cli",
      cli({
        enabledModelIds: ["gemini-x"],
        modelThinkingLevels: { "gemini-x": ["low"], none: [] },
      }),
      { model: "none" },
    ],
  ],
  barred1: [["openai", "k"]],
  // Pictures from their main model, from one they picked, and from none.
  main1: [
    ["openai-codex", oauth()],
    ["openai", "k"],
  ],
  picked1: [
    ["openai", "k"],
    ["openai", "k", { label: "Second" }],
  ],
  off1: [["openai", "k"]],
  shared1: [["openai-codex", oauth()]],
};

const role = (as, input, name) =>
  call("models/setRole", as, input, { name: `setRole ${name}`, unorderedLog: true });
/** The model of a person's connection by its place in the list. */
const own = (world, as, index, provider, modelId, extra) => ({
  provider,
  modelId,
  credentialId: world.id(`${as}-connection-${index}`),
  ...extra,
});
const mine = (index, provider, modelId, extra) => (world) =>
  own(world, "ann1", index, provider, modelId, extra);
const set = (name, purpose, primary, extra = {}, as = "ann1") =>
  role(
    as,
    (world) => ({
      role: purpose,
      ...(primary === undefined
        ? {}
        : { primary: typeof primary === "function" ? primary(world) : primary }),
      ...(typeof extra === "function" ? extra(world) : extra),
    }),
    `${as} ${purpose} ${name}`,
  );
const plain = (provider, modelId, extra) => ({ provider, modelId, ...extra });
const read = (as, purpose, name, extra = {}) =>
  call("models/role", as, { role: purpose, ...extra }, { name: `role ${as} ${purpose} ${name}` });
const replace = (name, from, to, extra = {}) =>
  call(
    "models/replaceFallback",
    "ann1",
    (world) => ({
      role: "main",
      key: JSON.stringify(from(world)),
      choice: typeof to === "function" ? to(world) : to,
      ...extra,
    }),
    { name: `replaceFallback ${name}`, unorderedLog: true },
  );
const media = (as, name, purpose, index, modelId, extra = {}) =>
  call(
    "models/setMedia",
    as,
    (world) => ({
      role: purpose,
      credentialId: index === null ? null : world.id(`${as}-connection-${index}`),
      modelId,
      ...extra,
    }),
    { name: `setMedia ${as} ${name}`, ...(extra.here ?? {}) },
  );

export async function seed(world) {
  for (const [person, connections] of Object.entries(PEOPLE)) {
    await world.person(person);
    await world.organization(`org-${person}`, { [person]: "owner" });
    await world.space(`space-${person}`, `org-${person}`, [person], { isDefault: true });
    await world.session(person, person, `org-${person}`);
    for (const [index, connection] of connections.entries())
      await connect(world, person, connection, index);
  }
  await world.owner.query(
    `UPDATE "organization" SET "allowPersonalModels" = false WHERE "id" = $1`,
    [world.id("org-barred1")],
  );
  await choice(world, "barred1", plain("openai", "gpt-5.2", { credentialId: 0 }));
  await choice(world, "barred1", plain("openai", "gpt-6-luna", { credentialId: 0, position: 1 }));
  await choice(world, "barred1", plain("groq", "x", { position: 2 }));
  await choice(world, "main1", plain("openai-codex", "gpt-6.3-astra"));
  await choice(world, "picked1", plain("openai", "dall-e-9", { credentialId: 1 }), {
    role: "image",
  });
  await choice(world, "off1", plain("none", "none"), { role: "image" });
  await choice(world, "shared1", plain("openai-codex", "gpt-6.3-astra", { credentialId: 0 }));
  // A second Space with its own copy, and an organization's model in it.
  await world.space("second1", "org-ann1", ["ann1"]);
  await world.space("third1", "org-ann1", ["ann1"]);
  const second = { spaceId: world.id("second1"), userId: world.id("ann1") };
  const customized = { ...second, setting: "models", createdAt: ago(1) };
  await world.insert("space_setting_overrides", customized);
  for (const space of ["second1", "third1", "space-shared1"])
    await world.owner.query(
      `UPDATE "space_members" SET "organizationModelConnectionId" = 'organization:x',
        "organizationModelProvider" = 'openai', "organizationModelId" = 'shared' WHERE "spaceId" = $1`,
      [world.id(space)],
    );
}

const there = within("second1");
const inThird = within("third1");
const inSpace = (step, where) => ({ ...step, ...where, name: `${step.name} elsewhere` });

export const steps = [
  { ...call("models/list", "ann1"), before: saved(null), unorderedLog: true },
  ...["main", "approval", "computer"].map((purpose) => read("ann1", purpose, "at first")),
  read("ann1", "main", "as another", { expectedUserId: "someone" }),
  ...["account", "space"].map((scope) => read("ann1", "main", scope, { scope })),
  // What cannot run is refused.
  set("a provider nobody has", "main", plain("nope", "x")),
  set("one without a connection", "main", plain("mistral", "mistral-large-latest")),
  set("one of nobody", "main", (world) => own(world, "one1", 0, "groq", "x")),
  set("one of another provider", "main", mine(0, "groq", "gpt-5.2")),
  set("an unknown model", "main", mine(0, "openai", "not-a-model")),
  set("no model", "main", mine(0, "openai", " ")),
  set("what a plan lacks", "main", mine(2, "openai-codex", "gpt-5.3-codex-spark")),
  set("what a plan lacks, with a key", "main", mine(4, "openai-codex", "gpt-5.3-codex-spark")),
  set("bought", "main", plain("openai", "gpt-5.2", { creditOfferingId: "offer" })),
  set("too much thinking", "main", mine(5, "groq", "openai/gpt-oss-20b", { thinkingLevel: "max" })),
  set("a server's unknown model", "main", mine(7, "openai-compatible", "zzz")),
  set(
    "a server's other thinking",
    "main",
    mine(7, "openai-compatible", "a", { thinkingLevel: "high" }),
  ),
  set("a program", "main", plain("antigravity-cli", "gemini-x"), {}, "tool1"),
  set(
    "a program as a backup",
    "main",
    undefined,
    { backups: [plain("antigravity-cli", "x")] },
    "tool1",
  ),
  set("a program for a screen", "computer", plain("antigravity-cli", "x"), {}, "tool1"),
  set("a program no one connects", "main", plain("opencode-cli", "x")),
  set("a decision model", "main", plain("groq", "openai/gpt-oss-safeguard-20b")),
  set("one that sees nothing", "computer", mine(5, "groq", "openai/gpt-oss-20b")),
  set("a server that sees nothing", "computer", mine(7, "openai-compatible", "b")),
  set("a server that sees", "computer", mine(7, "openai-compatible", "see")),
  set(
    "one that sees",
    "computer",
    mine(6, "anthropic", "claude-opus-5", { thinkingLevel: "high" }),
  ),
  set("one to check", "approval", mine(0, "openai", "gpt-6-luna")),
  set("nothing", "approval", null),
  set("neither", "main"),
  // What can is saved with its effort and connection kept.
  set("the first", "main", mine(0, "openai", "gpt-5.2", { thinkingLevel: "high" }), (world) => ({
    backups: [
      own(world, "ann1", 5, "groq", "openai/gpt-oss-20b"),
      own(world, "ann1", 1, "openai", "gpt-5.2", { thinkingLevel: "low" }),
      own(world, "ann1", 0, "openai", "gpt-5.2"),
      own(world, "ann1", 7, "openai-compatible", "see", { thinkingLevel: "low" }),
    ],
  })),
  set("the same again", "main", mine(0, "openai", "gpt-5.2")),
  set("the same without its connection", "main", plain("openai", "gpt-5.2")),
  set("without effort", "main", mine(0, "openai", "gpt-5.2", { thinkingLevel: null })),
  set("an old name", "main", plain("azure", "gpt-5.2")),
  set("a server's by name", "main", plain("openai-compatible", "c")),
  set("nothing else", "main", undefined, { backups: [] }),
  set("others", "main", undefined, (world) => ({
    backups: [
      own(world, "ann1", 5, "groq", "openai/gpt-oss-20b"),
      own(world, "ann1", 0, "openai", "gpt-5.2", { thinkingLevel: "low" }),
      own(world, "ann1", 1, "openai", "gpt-5.2"),
      own(world, "ann1", 2, "openai-codex", "gpt-6-luna"),
    ],
  })),
  read("ann1", "main", "with others"),
  // One backup in the place of another.
  replace("a gone one", () => ["groq", "nope", null], mine(1, "openai", "gpt-6-luna")),
  replace(
    "by itself",
    (w) => ["openai", "gpt-5.2", w.id("ann1-connection-1")],
    mine(1, "openai", "gpt-5.2"),
  ),
  replace(
    "by another there",
    (w) => ["openai", "gpt-5.2", w.id("ann1-connection-1")],
    mine(0, "openai", "gpt-5.2"),
  ),
  replace(
    "by one without a connection",
    (w) => ["openai-codex", "gpt-6-luna", w.id("ann1-connection-2")],
    plain("openai", "gpt-5.2"),
  ),
  replace(
    "by a new one",
    (w) => ["openai", "gpt-5.2", w.id("ann1-connection-1")],
    mine(6, "anthropic", "claude-opus-5"),
  ),
  replace("as another person", () => ["a", "b", null], mine(0, "openai", "gpt-5.2"), {
    expectedUserId: "x",
  }),
  read("ann1", "main", "after replacing"),
  // The list from before connections could differ.
  call("models/setBackups", "ann1", [plain("openai", "gpt-5.2")], { name: "setBackups one" }),
  call(
    "models/setBackups",
    "ann1",
    (world) => [
      own(world, "ann1", 0, "openai", "gpt-5.2"),
      own(world, "ann1", 1, "openai", "gpt-5.2"),
    ],
    { name: "setBackups two" },
  ),
  call("models/setBackups", "ann1", [plain("openai", "gpt-5.2")], { name: "setBackups unclear" }),
  call("models/setBackups", "ann1", [plain("openai", "nope")], { name: "setBackups unknown" }),
  call("models/setBackups", "ann1", [], { name: "setBackups none" }),
  // Each Space can have its own.
  inSpace(read("ann1", "main", "second"), there),
  inSpace(read("ann1", "main", "of the account", { scope: "account" }), there),
  inSpace(
    set("the account's from there", "main", mine(0, "openai", "gpt-6-luna"), { scope: "account" }),
    there,
  ),
  inSpace(
    set("its own", "main", mine(0, "openai", "gpt-6-luna"), { requireActiveOverride: true }),
    there,
  ),
  inSpace(set("its computer", "computer", mine(6, "anthropic", "claude-opus-5")), there),
  inSpace(
    set("before it has its own", "main", mine(0, "openai", "gpt-5.2"), {
      scope: "space",
      requireActiveOverride: true,
    }),
    inThird,
  ),
  inSpace(
    set("a copy not in use", "main", mine(0, "openai", "gpt-5.2"), { scope: "space" }),
    inThird,
  ),
  inSpace(set("only backups", "main", undefined, { backups: [] }), inThird),
  inSpace(set("this one's", "main", mine(0, "openai", "gpt-5.2")), inThird),
  ...["one1", "codex1", "spark1", "gone1", "home1", "tool1", "barred1"].flatMap((as) => [
    { ...call("models/list", as), unorderedLog: true },
    { ...call("models/forRole", as, { role: "approval" }), unorderedLog: true },
    ...["main", "approval"].map((purpose) => read(as, purpose, "")),
  ]),
  set("a live model", "main", plain("groq", "live-model"), {}, "one1"),
  set("an account's", "main", plain("openai-codex", "gpt-6-luna"), {}, "codex1"),
  set("an account's other", "main", plain("openai-codex", "gpt-5.3-codex-spark"), {}, "codex1"),
  set("a key's", "main", plain("openai-codex", "gpt-5.3-codex-spark"), {}, "spark1"),
  set("one to sign in to again", "main", plain("openai-codex", "gpt-6-luna"), {}, "gone1"),
  set("one at home", "main", plain("openai-compatible", "x"), {}, "home1"),
  set("one that is barred", "main", plain("openai", "gpt-5.2"), {}, "barred1"),
  set("nothing", "main", null, { backups: [] }, "barred1"),
  // Pictures and videos.
  ...["main1", "picked1", "off1", "shared1", "barred1"].map((as) =>
    call("models/media", as, {}, { name: `media ${as}` }),
  ),
  call("models/media", "shared1", { scope: "space" }, { name: "media of the Space" }),
  call("models/media", "shared1", { expectedUserId: "x" }, { name: "media as another" }),
  media("picked1", "another", "image", 0, "gpt-image-1"),
  media("picked1", "one it lacks", "image", 0, "gpt-5.2"),
  media("picked1", "a video", "video", 0, "gpt-image-1"),
  media("picked1", "none", "image", null, null),
  media("main1", "of the main model", "image", 0, "gpt-6.3-astra"),
  media("main1", "none", "image", null, null),
  media("barred1", "one", "image", 0, "gpt-image-1"),
  media("off1", "as another", "image", 0, "gpt-image-1", { expectedUserId: "x" }),
];

export const tables = [
  "user_model_role_choices",
  "space_model_role_choices",
  "space_members",
  "user_model_credentials",
];
