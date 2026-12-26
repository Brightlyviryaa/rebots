import { ago, DAY } from "../../world.mjs";
import { first, stored } from "../vault.mjs";

export const json = (value) => JSON.stringify(value);
export const server = (extra) =>
  json({ kind: "openai_compatible", baseUrl: "https://models.example.com/v1", ...extra });
export const key = (extra) => json({ kind: "api_key", key: "sk-test", ...extra });
const signedIn = { type: "oauth", access: "a", refresh: "r", expires: 5 };
export const oauth = (extra, credential) =>
  json({ kind: "oauth", credential: { ...signedIn, ...credential }, ...extra });
export const cli = (extra) => json({ kind: "cli", ...extra });
const soon = Date.now() - (Date.now() % DAY) + 2 * DAY;

/** The connections of each person, as `[provider, secret, more]`. */
const PEOPLE = {
  none: [],
  keys: [
    ["openai", "sk-plain", { model: "gpt-6", thinking: "high" }],
    ["anthropic", key({ zeroDataRetention: true, maxTokens: 9, contextWindow: 99, region: " " })],
    ["groq", key({ maxTokens: 1.5, contextWindow: -1, zeroDataRetention: "yes", models: {} })],
    ["cloudflare-ai-gateway", key({ accountId: " acc ", gatewayId: "gw", projectId: 4 })],
    ["google-vertex", key({ projectId: "p", region: "r", cacheCapabilities: { ttl: "1h" } })],
    ["azure-openai-responses", key({ models: { a: { maxTokens: 3 }, " ": {}, b: { x: 1 } } })],
    ["mistral", " { broken", { model: " null " }],
    ["xai", json({ kind: "later", key: "a" })],
    ["deepseek", json({ kind: "api_key", key: "" })],
    ["cerebras", json({ kind: "api_key", key: "  " })],
    ["together", null],
    ["zai", false],
    ["openai", "sk-old", { old: true, model: "", label: "Old" }],
  ],
  accounts: [
    ["anthropic", oauth(), { connected: 26 }],
    ["anthropic", oauth(), { connected: 2 }],
    ["anthropic", oauth({ signInExpiresAt: soon + 0.5, maxTokens: 7 })],
    ["anthropic", oauth({}, { refreshExpires: soon })],
    ["anthropic", oauth({ reconnectRequired: true, models: { a: { reasoning: true } } })],
    ["openai-codex", oauth({ signInExpiresAt: soon })],
    ["openai-codex", oauth({ signInExpiresAt: soon + 9 * DAY })],
    ["openai-codex", json({ ...signedIn, refreshExpires: soon }), { model: "gpt-6-luna" }],
    ["openai-codex", oauth({ reconnectRequired: "yes" }, { access: 3 })],
    ["openai-codex", oauth({ signInExpiresAt: "soon", contextWindow: 5, enabledModelIds: ["a"] })],
    ["claude-code", cli({ enabledModelIds: ["a", " ", "a", 4], maxTokens: 5 }), { model: "b" }],
    [
      "claude-code",
      cli({
        modelThinkingLevels: { " a ": ["high", " low ", "high", "x"], b: "low", " ": ["low"] },
      }),
    ],
    ["claude-code", cli({ modelThinkingLevels: { b: 4 }, models: { a: { images: true } } })],
  ],
  servers: [
    ["openai-compatible", server(), { model: "m1", sees: true }],
    ["openai-compatible", server({ apiKey: "k", reasoning: true, enabledModelIds: ["m2", "m1"] })],
    [
      "openai-compatible",
      server({ enabledModelIds: ["a", "b", " b ", "null"], visionModelIds: ["a ", ""] }),
      { model: "a" },
    ],
    [
      "openai-compatible",
      server({
        baseUrl: " http://10.0.0.1/v1 ",
        headers: { " X-A ": "b", "x-b": "c" },
        maxImagesPerPrompt: 5,
        cacheCapabilities: null,
        enabledModelIds: ["a", "b"],
        listedModels: { a: { images: false, maxTokens: 50_000, contextWindow: 60_000 } },
      }),
    ],
    [
      "openai-compatible",
      server({
        enabledModelIds: ["a", "b", "c", "d", "e", "f"],
        listedModels: {
          a: { displayName: "Big  Model", maxTokens: 100_000, contextWindow: 200_000 },
          b: { displayName: " Big Model ", reasoning: false, maxTokens: 100_000 },
          c: { displayName: "Small", thinkingLevels: ["max", "low"], maxTokens: 100 },
          d: { displayName: "e", thinkingLevels: [], images: false },
          e: { displayName: "bad\u202ename" },
          f: { displayName: "Big Model", maxTokens: 10, contextWindow: 9 },
          " ": { displayName: "Nothing" },
        },
        models: {
          a: { maxTokens: 5, contextWindow: 50 },
          b: {},
          c: { reasoning: false },
          d: { maxTokens: -1 },
        },
      }),
      { model: "c", thinking: "low" },
    ],
    [
      "openai-compatible",
      server({
        apiProtocol: "anthropic-messages",
        maxTokens: 100,
        enabledModelIds: ["claude-opus-5", "claude-haiku-4-5", "x"],
        listedModels: { x: { thinkingLevels: ["low"] } },
      }),
      { model: "claude-opus-5" },
    ],
    [
      "openai-compatible",
      server({ apiProtocol: "anthropic-messages", reasoning: false }),
      { model: "x" },
    ],
    [
      "openai-compatible",
      server({ enabledModelIds: ["scripted", "claude-opus-5"], maxTokens: 9, reasoning: true }),
      { model: "scripted" },
    ],
    ["openai-compatible", server({ enabledModelIds: [], contextWindow: 9, maxTokens: 9 })],
    ["openai-compatible", key({ maxTokens: 4 }), { model: "a", sees: true }],
    ["openai-compatible", server({ apiProtocol: "odd" })],
    ["openai-compatible", server({ baseUrl: "not an address", enabledModelIds: ["a"] })],
    ["anthropic", server({ enabledModelIds: ["a"], maxTokens: 3 }), { model: "b" }],
  ],
  hosted: [
    ["openai-compatible", server({ baseUrl: "https://ollama.com/v1", apiKey: "k", headers: {} })],
    ["openai-compatible", server({ baseUrl: "https://ollama.com/api/../v1/models/" })],
    ["openai-compatible", server({ baseUrl: "https://OLLAMA.com/CHAT/Completions" })],
    [
      "openai-compatible",
      server({
        baseUrl: "https://api.deepinfra.com/v1/openai",
        apiKey: " ",
        headers: { "X-Secret": "hidden" },
        enabledModelIds: ["a", "b"],
        visionModelIds: ["b"],
        maxImagesPerPrompt: 3,
        apiProtocol: "openai-responses",
        listedModels: { a: { displayName: "A", maxImagesPerPrompt: 4, thinkingLevel: "low" } },
        models: { b: { thinkingLevel: "low" } },
      }),
      { model: "a" },
    ],
    ["openai-compatible", server({ baseUrl: "https://a:b@ollama.com/v1" })],
    ["openai-compatible", server({ baseUrl: "ftp://ollama.com/v1" })],
    ["openai-compatible", server({ baseUrl: "https://api.concentrate.ai/v1beta" })],
    ["openai-compatible", server({ baseUrl: "https://api.concentrate.ai/v1" }), { old: true }],
    // One that was kept for another key, one that nothing fits, and one that is still good.
    ["openai", key(), { display: { kind: "api_key", hasKey: false, version: "other" } }],
    ["openai", key(), { display: { kind: "later" } }],
    ["openai", key(), { display: { kind: "api_key", hasKey: false, maxTokens: 6 }, current: true }],
    ["openai", key(), { display: false, current: true }],
  ],
  backed: [["openai", "k"]],
  // Their main model runs on a connection last saved with another one.
  moved: [
    ["openai-compatible", server({ enabledModelIds: ["a"] }), { model: "b", thinking: "low" }],
    ["openai-compatible", server({ enabledModelIds: ["c"] }), { model: "c" }],
  ],
  lacks: [["openai-compatible", server({ enabledModelIds: ["a", "c"] }), { model: "a" }]],
  silent: [["openai-compatible", server(), { model: "a" }]],
  tool: [["claude-code", cli({ enabledModelIds: ["a"] }), { model: "b" }]],
  barred: [["openai", "k"]],
  leaver: [
    ["openai", "k", { model: "gpt-6" }],
    ["openai", "k"],
    ["azure", "k"],
    ["azure-openai-responses", "k"],
    ["groq", "k"],
    ["xai", "k"],
    ["openai-codex", oauth()],
    ["openai-codex", oauth()],
  ],
};
const MAIN = {
  accounts: { provider: "anthropic", modelId: "claude-opus-5", credentialId: 1 },
  backed: { provider: "openai", modelId: "gpt-6", thinkingLevel: "odd" },
  moved: { provider: "openai-compatible", modelId: "a", thinkingLevel: "high" },
  lacks: { provider: "openai-compatible", modelId: "z", credentialId: 0 },
  silent: { provider: "openai-compatible", modelId: "z" },
  tool: { provider: "claude-code", modelId: "z", credentialId: 0 },
  leaver: { provider: "openai", modelId: "gpt-6", credentialId: 0 },
};

export async function connect(world, person, [provider, text, more = {}], index) {
  const { old, model, thinking, sees = false, label = `C${index}`, connected = 1 } = more;
  const [id, secret] = ["connection", "secret"].map((part) =>
    world.id(`${person}-${part}-${index}`),
  );
  if (text !== null) {
    const ciphertext = text === false ? "v2:broken" : old ? first(text) : stored(text, secret);
    await world.insert("secrets", {
      id: secret,
      userId: world.id(person),
      kind: "model",
      ciphertext,
      createdAt: ago(connected),
    });
    if (more.display !== undefined)
      await world.owner.query(
        `UPDATE "secrets" SET "modelDisplay" = CASE WHEN $3 AND $2::jsonb <> 'false'
          THEN $2::jsonb || jsonb_build_object('version', encode(sha256("ciphertext"::bytea), 'hex'))
          ELSE $2::jsonb END WHERE "id" = $1`,
        [secret, json(more.display), Boolean(more.current)],
      );
  }
  await world.insert("user_model_credentials", {
    id,
    userId: world.id(person),
    provider,
    label,
    secretId: secret,
    supportsImages: sees,
    createdAt: ago(40 - index),
    updatedAt: ago(20 - (index % 3)),
  });
  if (model !== undefined)
    await world.insert("user_model_preferences", {
      userId: world.id(person),
      credentialId: id,
      modelId: model,
      thinkingLevel: thinking ?? null,
      updatedAt: ago(1 + (index % 2)),
    });
}

export const choice = (world, person, { credentialId, ...row }, extra = {}) =>
  world.insert(extra.spaceId ? "space_model_role_choices" : "user_model_role_choices", {
    userId: world.id(person),
    role: "main",
    position: 0,
    ...row,
    credentialId:
      credentialId === undefined ? null : world.id(`${person}-connection-${credentialId}`),
    ...extra,
  });

async function pinned(world, name, provider, extra = {}, space = "space-leaver") {
  await world.bot(name, "leaver", space, { name, modelProvider: provider, ...extra });
}

export async function seed(world) {
  for (const [person, connections] of Object.entries(PEOPLE)) {
    await world.person(person);
    await world.organization(`org-${person}`, { [person]: "owner" });
    await world.space(`space-${person}`, `org-${person}`, [person], { isDefault: true });
    await world.session(person, person, `org-${person}`);
    for (const [index, connection] of connections.entries())
      await connect(world, person, connection, index);
    if (MAIN[person]) await choice(world, person, MAIN[person]);
  }
  await world.owner.query(
    `UPDATE "organization" SET "allowPersonalModels" = false WHERE "id" = $1`,
    [world.id("org-barred")],
  );
  const backups = [
    { provider: "openai", modelId: "gpt-6-luna", credentialId: 0 },
    { provider: "openrouter", modelId: "a", creditOfferingId: "offer" },
    { provider: "groq", modelId: "b" },
  ];
  for (const [index, backup] of backups.entries())
    await choice(world, "backed", { ...backup, position: index + 1 });
  // One who runs an organization's model in a second Space.
  await world.space("backed-second", "org-backed", ["backed"]);
  await world.owner.query(
    `UPDATE "space_members" SET "organizationModelConnectionId" = 'organization:x',
      "organizationModelProvider" = 'openai', "organizationModelId" = 'shared' WHERE "spaceId" = $1`,
    [world.id("backed-second")],
  );

  await world.space("leaver-second", "org-leaver", ["leaver"]);
  const second = { spaceId: world.id("leaver-second") };
  await choice(world, "leaver", { provider: "openai", modelId: "a", credentialId: 1 }, second);
  await choice(world, "leaver", { provider: "groq", modelId: "a", position: 1 }, second);
  const more = [
    { provider: "azure", modelId: "a", role: "approval" },
    { provider: "groq", modelId: "a", role: "approval", position: 1, creditOfferingId: "o" },
    { provider: "openai", modelId: "a", role: "approval", position: 2 },
    { provider: "azure-openai-responses", modelId: "a", position: 1, credentialId: 2 },
    { provider: "xai", modelId: "a", position: 2 },
  ];
  for (const row of more) await choice(world, "leaver", row);
  for (const name of ["zoe", "abe", "kim", "lee"]) await pinned(world, name, "groq");
  await pinned(world, "gone", "groq", { archivedAt: ago(1) });
  await pinned(world, "az", "azure-openai-responses", {}, "leaver-second");
  await pinned(world, "x", "xai");
  await world.space("left-behind", "org-leaver", []);
  await pinned(world, "behind", "xai", {}, "left-behind");
  const routine = (name, bot, provider, active = true) =>
    world.insert("routines", {
      id: world.id(`routine-${name}`),
      spaceId: world.id("space-leaver"),
      botId: world.id(bot),
      userId: world.id("leaver"),
      name,
      prompt: "Go",
      crons: ["0 9 * * *"],
      timezone: "UTC",
      active,
      modelProvider: provider,
      createdAt: ago(3),
      updatedAt: ago(2),
    });
  await routine("daily", "x", "xai");
  await routine("asleep", "x", "xai", false);
  await routine("ended", "gone", "xai");
  await routine("groqs", "x", "groq");
  await world.insert("user_voice_credentials", {
    id: world.id("voice"),
    userId: world.id("leaver"),
    provider: "xai",
    secretId: world.id("leaver-secret-5"),
    updatedAt: ago(1),
  });
  const signIns = [
    ["new", null, { ciphertext: "x" }],
    ["renews", 6, { surface: "ios", connectNumber: 2 }],
    ["left", 6, { surface: "odd", connectNumber: 3, leftAt: ago(1) }],
    ["other", 7, { surface: "web" }],
    ["done", 6, { status: "connected" }],
    ["stuck", 6, { status: "saving", leaseExpiresAt: ago(1) }],
    ["elsewhere", 6, { provider: "anthropic" }],
  ];
  for (const [name, index, extra] of signIns) {
    const connection = index === null ? null : world.id(`leaver-connection-${index}`);
    const [user, space] = [world.id("leaver"), world.id("leaver-second")];
    await world.insert("model_oauth_sessions", {
      id: world.id(`sign-in-${name}`),
      spaceId: space,
      userId: user,
      provider: "openai-codex",
      scope: json([user, space, "openai-codex", connection]),
      ...extra,
    });
  }

  for (const person of ["chief", "plain"]) {
    await world.person(person);
    await world.organization(`org-${person}`, { [person]: "owner" });
    await world.space(`space-${person}`, `org-${person}`, [person], { isDefault: true });
    await world.session(person, person, `org-${person}`);
  }
  await policies(world);
}

async function policies(world) {
  await world.person("guide");
  await world.person("mate");
  await world.organization("org-guide", { guide: "owner", mate: "member" });
  await world.space("limited", "org-guide", ["guide", "mate"], { isDefault: true });
  await world.space("free", "org-guide", ["guide", "mate"]);
  await world.space("half", "org-guide", ["guide"]);
  await world.owner.query(
    `UPDATE "space_members" SET "role" = 'owner' WHERE "userId" = $1 AND "spaceId" <> $2`,
    [world.id("guide"), world.id("half")],
  );
  for (const person of ["guide", "mate"]) await world.session(person, person, "org-guide");
  const policy = (space, values) =>
    world.insert("space_policies", { spaceId: world.id(space), updatedAt: ago(1), ...values });
  await policy("limited", {
    modelProvider: "openai",
    modelId: "gpt-6",
    membersCreateBots: false,
    restrictTools: true,
    allowedTools: ["app:gmail", "app:gone", "mcp:x", "app:slack"],
  });
  await policy("half", { modelProvider: "openai", allowedTools: ["app:gmail"] });
  const [limited, free] = [world.id("limited"), world.id("free")];
  const of = (person, spaceId) => ({ userId: world.id(person), spaceId });
  const shared = { organizationId: world.id("org-guide") };
  const app = (name, provider, days, owner, extra = {}) =>
    world.insert("connections", {
      id: world.id(`app-${name}`),
      connectorId: "x",
      provider,
      displayName: name,
      status: "connected",
      createdAt: ago(days),
      updatedAt: ago(days),
      ...owner,
      ...extra,
    });
  await app("Slack 2", "slack", 2, of("mate", limited));
  await app("Slack", " SLACK ", 3, of("guide", limited));
  await app("Ended", "linear", 3, of("guide", limited), { status: "revoked" });
  await app("Elsewhere", "notion", 4, of("guide", free));
  await app("Everyone", "github", 5, shared);
  const plugin = (name, owner, config = {}, kind = "plugin") =>
    world.insert("capability_installs", {
      id: world.id(`install-${name}`),
      kind,
      name,
      source: name,
      config: json(config),
      createdAt: ago(3),
      ...owner,
    });
  await plugin("Zed", of("mate", limited));
  await plugin("Skills", of("mate", limited), { parts: ["skills"] });
  await plugin("Both", of("mate", limited), { parts: ["skills", "connector"] });
  await plugin("Odd", of("mate", limited), { parts: ["skills", "later"] });
  await plugin("Api", of("mate", free), {}, "api");
  await plugin("Every", { ...of("mate", free), allSpaces: true }, {}, "api");
  await plugin("Skill", of("mate", limited), {}, "skill");
  await plugin("Shared", shared, {}, "graphql");
  await plugin("Listed", of("guide", free), {}, "api");
  await world.insert("capability_install_spaces", {
    installId: world.id("install-Listed"),
    spaceId: limited,
    userId: world.id("guide"),
  });
  const tools = (name, owner, extra = {}) =>
    world.insert("mcp_servers", {
      id: world.id(`server-${name}`),
      slug: name,
      name,
      transport: "http",
      createdAt: ago(3),
      updatedAt: ago(3),
      ...owner,
      ...extra,
    });
  await tools("mine", of("guide", limited));
  await tools("theirs", of("mate", limited), { enabled: false });
  await tools("installed", of("mate", limited), { installId: world.id("install-Zed") });
  await tools("free", of("mate", free));
  await tools("everywhere", { ...of("mate", free), allSpaces: true });
  await tools("listed", of("mate", free));
  await world.insert("mcp_server_spaces", {
    serverId: world.id("server-listed"),
    spaceId: limited,
    userId: world.id("mate"),
  });
  await tools("shared", shared);
}

export const call = (path, as, input, extra = {}) => ({
  call: path,
  as,
  name: `${path} ${as} ${json(input) ?? ""}`,
  input,
  ...extra,
});
export const within = (space) => ({
  headers: (world) => ({ "x-rakazo-space-id": world.id(space) }),
});
const connection = (provider, index, person = "leaver") => [
  (world) => ({ provider, credentialId: world.id(`${person}-connection-${index}`) }),
  { name: `${provider} ${person} ${index}` },
];
const preview = (provider, index, person) => {
  const [input, { name }] = connection(provider, index, person);
  return call("models/disconnectPreview", "leaver", input, { name: `preview ${name}` });
};
const end = (provider, index, person) => {
  const [input, { name }] = connection(provider, index, person);
  return call("models/disconnect", "leaver", input, { name: `disconnect ${name}` });
};
/** What administrators saved for the whole server, until the next step says otherwise. */
export const saved = (values) => async (world) => {
  await world.owner.query(`DELETE FROM "deployment_settings"`);
  const { text, ...rest } = values ?? {};
  const sealed = text === undefined ? {} : { ciphertext: stored(text, "deployment-model") };
  if (values)
    await world.insert("deployment_settings", {
      updatedAt: new Date(),
      ...rest,
      ...(text === undefined ? {} : { deploymentModelCredentialCipher: sealed.ciphertext }),
    });
};
const shared = (name, values) =>
  call("models/deployment/get", "chief", undefined, { name, before: saved(values) });
const on = (provider, modelId, text) => ({
  deploymentModelProvider: provider,
  deploymentModelId: modelId,
  text,
});

const none = { model: null, membersCreateBots: true, allowedTools: null };
const limit = (as, space, name, values, extra = {}) =>
  call(
    "spacePolicy/save",
    as,
    (world) => ({ ...none, ...(typeof values === "function" ? values(world) : values) }),
    {
      name: `spacePolicy/save ${as} in ${space} ${name}`,
      before: saved(null),
      unorderedLog: true,
      ...within(space),
      ...extra,
    },
  );
const offers = { before: saved(on("deepseek", "deepseek-flash", "sk")) };
const pick = (provider, modelId) => ({ model: { provider, modelId } });
const items = (...names) =>
  function allowed(world) {
    return { allowedTools: names.map((name) => name.replace(/<(.+)>/, (_, id) => world.id(id))) };
  };
const policySteps = [
  limit("mate", "limited", "as a member", none),
  limit("mate", "limited", "another model as a member", pick("openai", "x")),
  limit("guide", "half", "without owning it", none),
  limit("guide", "limited", "the same model", pick("openai", "gpt-6")),
  limit("guide", "limited", "a model of nobody", pick("openai", "gpt-5.2")),
  limit("guide", "limited", "this server's model", pick("deepseek", "deepseek-flash"), offers),
  limit("guide", "limited", "another of its provider", pick("deepseek", "deepseek-pro"), offers),
  limit("guide", "limited", "a model it no longer offers", pick("deepseek", "deepseek-flash")),
  limit("guide", "limited", "nothing", none),
  limit("guide", "limited", "nothing again", none),
  limit("guide", "limited", "no tools", { allowedTools: [] }),
  limit("guide", "limited", "no new bots", { membersCreateBots: false }),
  limit("guide", "limited", "apps in any case", {
    allowedTools: [
      "app:Slack",
      "app:slack",
      "app:Zeta",
      "app:\u{1F600}",
      "app:\uFF5E",
      "app:gmail",
    ],
  }),
  limit("guide", "limited", "a key without a kind", { allowedTools: ["slack"] }),
  limit(
    "guide",
    "limited",
    "tools of everyone",
    items(
      ...["mine", "theirs", "installed", "free", "everywhere", "listed", "shared", "nothing"].map(
        (name) => `mcp:<server-${name}>`,
      ),
      ...["Zed", "Skills", "Api", "Every", "Skill", "Shared", "Listed", "Nothing"].map(
        (name) => `capability:<install-${name}>`,
      ),
      "app:gmail",
    ),
  ),
  limit("guide", "free", "in a Space without one", items("mcp:<server-listed>", "app:x")),
  limit("guide", "free", "none of its own", items("mcp:<server-mine>")),
];

export const steps = [
  ...Object.keys(PEOPLE).flatMap((as) => [
    call("models/credentials", as, undefined, { unorderedLog: true, before: saved(null) }),
    // The second time nothing has to be opened that may be kept.
    call("models/credentials", as, undefined, { name: `again ${as}`, unorderedLog: true }),
    call("models/backups", as),
    call("models/list", as, undefined, { unorderedLog: true }),
    ...["main", "approval", "computer"].flatMap((role) => [
      call("models/forRole", as, { role }, { unorderedLog: true }),
      call("models/role", as, { role }, { unorderedLog: true }),
    ]),
    call("models/media", as, {}),
  ]),
  call("models/credentials", "backed", undefined, {
    name: "models/credentials in the second Space",
    ...within("backed-second"),
  }),
  call(
    "models/role",
    "backed",
    { role: "main" },
    { name: "role there", ...within("backed-second") },
  ),
  call(
    "models/role",
    "backed",
    { role: "main", scope: "account" },
    {
      name: "role of the account there",
      ...within("backed-second"),
    },
  ),
  call("models/media", "backed", {}, { name: "media there", ...within("backed-second") }),
  call("models/rename", "keys", (world) => ({
    credentialId: world.id("keys-connection-0"),
    label: "  New \u202e name ",
  })),
  call("models/rename", "keys", (world) => ({
    credentialId: world.id("moved-connection-0"),
    label: "Not mine",
  })),
  call("models/rename", "keys", (world) => ({
    credentialId: world.id("keys-connection-0"),
    label: " ",
  })),
  preview("openai", 0),
  preview("openai", 1),
  preview("azure", 2),
  preview("azure-openai-responses", 3),
  preview("groq", 4),
  preview("xai", 5),
  preview("xai", 4),
  preview("openai", 0, "keys"),
  end("openai", 0, "keys"),
  end("xai", 4),
  end("openai-codex", 6),
  end("openai", 1),
  preview("openai", 0),
  end("openai", 0),
  end("azure", 3),
  end("azure", 2),
  end("xai", 5),
  call("models/disconnect", "leaver", { provider: "groq" }),
  // Several sign-ins end, in no particular order.
  call("models/disconnect", "leaver", { provider: "openai-codex" }, { unorderedLog: true }),
  call("models/disconnect", "leaver", { provider: "openai" }),
  call("models/disconnect", "leaver", {}),
  call("models/credentials", "leaver", undefined, { name: "what is left", unorderedLog: true }),
  call("models/deployment/get", "plain"),
  shared("nothing shared"),
  shared("a shared key", on(" deepseek ", " deepseek-flash ", "sk")),
  shared("one the catalog lacks", on("deepseek", "x", "sk")),
  shared("one signed in for", on("openai-codex", "gpt-6-luna", "sk")),
  shared("a server", on("openai-compatible", "x", server({ apiKey: "k" }))),
  shared("a server without a key", on("openai-compatible", "x", server())),
  shared("a server's key alone", on("openai-compatible", "x", "sk")),
  shared("a server that is an account", on("openai-compatible", "x", oauth())),
  shared("a broken server", on("openai-compatible", "x", server({ baseUrl: "" }))),
  shared("a server nobody can open", {
    ...on("openai-compatible", "x"),
    deploymentModelCredentialCipher: "v2:broken",
  }),
  shared("while members buy theirs", {
    ...on("deepseek", "deepseek-flash", "sk"),
    modelCreditsEnabled: true,
  }),
  ...["limited", "free", "half"].flatMap((space) =>
    (space === "half" ? ["guide"] : ["guide", "mate"]).map((as) =>
      call("spacePolicy/get", as, undefined, {
        name: `spacePolicy/get ${as} in ${space}`,
        before: saved(null),
        ...within(space),
      }),
    ),
  ),
  ...policySteps,
];

export const tables = [
  "user_model_credentials",
  "user_model_preferences",
  "user_model_role_choices",
  "space_model_role_choices",
  "model_oauth_sessions",
  "space_policies",
  "audit_events",
];

export const queries = {
  // What is kept names the secret it was read from, which differs between the two.
  secrets: `SELECT jsonb_build_object('id', "id", 'shown', "modelDisplay" - 'version', 'current',
      "modelDisplay" ->> 'version' = encode(sha256("ciphertext"::bytea), 'hex')) AS row
    FROM "secrets" WHERE "id" LIKE $1 AND jsonb_typeof("modelDisplay") = 'object'
    UNION ALL SELECT jsonb_build_object('id', "id", 'shown', "modelDisplay") FROM "secrets"
    WHERE "id" LIKE $1 AND jsonb_typeof("modelDisplay") IS DISTINCT FROM 'object'`,
};
