import { ago, DAY } from "../world.mjs";
import { stored } from "./vault.mjs";

const own = (extra = {}) => ({ provider: "anthropic", modelId: "claude-sonnet-5-6", ...extra });
const custom = (extra = {}) => ({ provider: "openai-compatible", modelId: "m1", ...extra });
const server = (extra) =>
  JSON.stringify({ kind: "openai_compatible", baseUrl: "http://10.0.0.1/v1", ...extra });
const listing = (...enabledModelIds) => server({ enabledModelIds });

/**
 * What each person connected and chose, as `[provider, secret, saved model, days since]` and rows
 * of a purpose.
 */
const PEOPLE = {
  none: {},
  pinned: {
    connections: [
      ["anthropic", "k", null, 3],
      ["anthropic", "k", null, 1],
    ],
    main: [own({ credentialId: 0 })],
  },
  mismatch: { connections: [["openai", "k"]], main: [own({ credentialId: 0 })] },
  newest: {
    connections: [
      ["anthropic", "k", null, 3],
      ["anthropic", "k", null, 1],
    ],
    main: [own()],
  },
  preferred: {
    connections: [
      ["anthropic", "k", "claude-sonnet-5-6", 3],
      ["anthropic", "k", "other", 2],
      ["anthropic", "k", null, 1],
    ],
    main: [own()],
  },
  latest: {
    connections: [
      ["anthropic", "k", "one", 3],
      ["anthropic", "k", " null ", 2],
      ["anthropic", "k", null, 1],
    ],
    main: [own()],
  },
  unconnected: { main: [own()] },
  azure: {
    connections: [["azure-openai-responses", "k"]],
    main: [{ provider: "azure", modelId: "gpt-6-luna" }],
  },
  legacy: {
    connections: [["azure", "k"]],
    main: [{ provider: "azure-openai-responses", modelId: "gpt-6-luna" }],
  },
  credits: { connections: [["anthropic", "k"]], main: [own({ creditOfferingId: "o" })] },
  "custom-default": { connections: [["openai-compatible", "{", "m1"]], main: [custom()] },
  "custom-own": {
    connections: [
      ["openai-compatible", listing("m2", "m1"), "m2", 2],
      ["openai-compatible", listing("m1"), null, 1],
    ],
    main: [custom()],
  },
  "custom-other": {
    connections: [
      ["openai-compatible", listing("m2"), "m2", 2],
      ["openai-compatible", listing("m1"), null, 4],
      ["openai-compatible", listing(" m1", "m1", 3), null, 3],
      ["openai-compatible", listing("m3"), null, 1],
    ],
    main: [custom()],
  },
  "custom-silent": {
    connections: [
      ["openai-compatible", server(), "m2", 2],
      ["openai-compatible", listing("m3"), null, 1],
    ],
    main: [custom()],
  },
  "custom-odd": {
    connections: [
      ["openai-compatible", "plain key", "m2", 1],
      ["openai-compatible", server({ enabledModelIds: ["m1"], headers: { Host: "a" } }), null, 2],
      ["openai-compatible", server({ enabledModelIds: ["m1"], apiProtocol: "odd" }), null, 3],
      [
        "openai-compatible",
        JSON.stringify({ kind: "openai_compatible", baseUrl: " ", enabledModelIds: ["m1"] }),
        null,
        4,
      ],
      ["openai-compatible", JSON.stringify({ kind: "cli", enabledModelIds: ["m1"] }), null, 5],
      ["openai-compatible", null, null, 6],
      ["openai-compatible", false, null, 7],
      [
        "openai-compatible",
        server({ enabledModelIds: ["m1"], headers: { "X-A": "b" }, apiProtocol: "responses" }),
        null,
        8,
      ],
    ],
    main: [custom()],
  },
  refused: { connections: [["anthropic", "k"]], main: [own({ credentialId: 0 })], personal: false },
  "refused-loose": { connections: [["anthropic", "k"]], main: [own()], personal: false },
  "small-model": {
    connections: [["openai", "k"]],
    main: [{ provider: "openai", modelId: "gpt-6" }],
  },
  "no-small-model": { connections: [["groq", "k"]], main: [{ provider: "groq", modelId: "a" }] },
  checker: { connections: [["anthropic", "k"]], approval: [own({ credentialId: 0 })] },
  "checker-gone": { main: [own()], connections: [["groq", "k"]], approval: [own()] },
  "checker-backups": {
    connections: [["groq", "k"]],
    approval: [own(), { provider: "groq", modelId: "a", credentialId: 0 }],
  },
  "only-backups": {
    connections: [["groq", "k"]],
    approval: [null, { provider: "groq", modelId: "a" }],
  },
  "backups-gone": {
    connections: [["openai", "k"]],
    main: [{ provider: "openai", modelId: "gpt-6" }],
    approval: [null, own()],
  },
  router: { connections: [["openrouter", "k"]] },
  paid: { approval: [{ provider: "openrouter", modelId: "a" }], balance: 5 },
  spent: { approval: [{ provider: "openrouter", modelId: "a" }], balance: 0 },
};

async function choices(world, table, person, purpose, rows, extra = {}) {
  for (const [position, row] of (rows ?? []).entries()) {
    if (!row) continue;
    const { credentialId, ...rest } = row;
    await world.insert(table, {
      userId: world.id(person),
      role: purpose,
      position,
      ...rest,
      credentialId:
        credentialId === undefined ? null : world.id(`${person}-connection-${credentialId}`),
      ...extra,
    });
  }
}

export async function seed(world) {
  for (const [name, { connections = [], main, approval, personal, balance }] of Object.entries(
    PEOPLE,
  )) {
    const person = `me-${name}`;
    await world.person(person);
    await world.organization(`org-${person}`, { [person]: "owner" });
    await world.space(`space-${person}`, `org-${person}`, [person], { isDefault: true });
    await world.session(person, person, `org-${person}`);
    for (const [index, [provider, text, model, days = 1]] of connections.entries()) {
      const [id, secret] = [`${person}-connection-${index}`, `${person}-secret-${index}`].map(
        (part) => world.id(part),
      );
      if (text !== null)
        await world.insert("secrets", {
          id: secret,
          userId: world.id(person),
          kind: "model",
          ciphertext: text === false ? "v2:broken" : stored(text, secret),
        });
      await world.insert("user_model_credentials", {
        id,
        userId: world.id(person),
        provider,
        label: "One",
        secretId: secret,
        createdAt: ago(9),
        updatedAt: ago(days),
      });
      if (model !== undefined && model !== null)
        await world.insert("user_model_preferences", {
          userId: world.id(person),
          credentialId: id,
          modelId: model,
          updatedAt: ago(days),
        });
    }
    await choices(world, "user_model_role_choices", person, "main", main);
    await choices(world, "user_model_role_choices", person, "approval", approval);
    if (personal === false)
      await world.owner.query(
        `UPDATE "organization" SET "allowPersonalModels" = false WHERE "id" = $1`,
        [world.id(`org-${person}`)],
      );
    if (balance !== undefined)
      await world.insert("model_credit_accounts", {
        organizationId: world.id(`org-${person}`),
        balanceMicros: balance,
        updatedAt: ago(1),
      });
  }
  // One whose Space has models of its own, and one who picked the organization's there.
  for (const person of ["me-pinned", "me-newest"])
    await world.space(`${person}-second`, `org-${person}`, [person]);
  await world.insert("space_setting_overrides", {
    spaceId: world.id("me-pinned-second"),
    userId: world.id("me-pinned"),
    setting: "models",
  });
  const space = { spaceId: world.id("me-pinned-second") };
  await choices(
    world,
    "space_model_role_choices",
    "me-pinned",
    "main",
    [own({ modelId: "of-space" })],
    space,
  );
  await choices(world, "space_model_role_choices", "me-pinned", "approval", [own()], space);
  await world.owner.query(
    `UPDATE "space_members" SET "organizationModelConnectionId" = 'organization:x',
      "organizationModelProvider" = 'openai', "organizationModelId" = 'shared' WHERE "spaceId" = $1`,
    [world.id("me-newest-second")],
  );

  await world.person("chief");
  for (const person of ["chief", "unproved", "granted"]) {
    if (person !== "chief")
      await world.person(person, {
        serverAdmin: person === "granted",
        emailVerified: person === "granted",
      });
    await world.organization(`org-${person}`, { [person]: "owner" });
    await world.space(`space-${person}`, `org-${person}`, [person], { isDefault: true });
    await world.session(person, person, `org-${person}`);
  }
  await world.owner.query(
    `UPDATE "user" SET "labs" = '{odd,mail,board}', "botAvatarSet" = 'later', "locale" = 'id',
      "trialModelPicker" = 'classic', "streamReplies" = false, "dismissedChangelogIds" = '{a,a,2026-12-point-and-ask}'
      WHERE "id" = $1`,
    [world.id("bob")],
  );
  await world.space("second", "org", ["ann", "bob"]);
  const bots = [
    ["plain", "home"],
    ["pinned", "home", { avatarSetPinned: true }],
    ["same", "home", { avatarSet: "birds" }],
    ["second", "second", { avatarSet: "matte" }],
    ["shy", "home", { conversationMode: "private", description: "Shy" }],
    ["threadless", "home"],
    ["other", "home", {}, "bob"],
  ];
  for (const [name, space, extra, person = "ann"] of bots) {
    await world.bot(name, person, space, { createdAt: ago(3), ...extra });
    if (name !== "threadless")
      await world.thread(`${name}-chat`, name, {
        spaceId: world.id(space),
        userId: world.id(person),
        nextEventSeq: 4,
      });
  }
  await world.insert("threads", {
    id: world.id("shy-bob"),
    spaceId: world.id("home"),
    memberBotId: world.id("shy"),
    memberUserId: world.id("bob"),
    userId: world.id("bob"),
  });
  // Far enough from now that both worlds see each time on the same side of it.
  const day = new Date(Math.floor(Date.now() / DAY) * DAY + 3 * DAY);
  const at = (hours) => new Date(day.getTime() + hours * 3_600_000);
  const routine = (name, crons, extra = {}) =>
    world.insert("routines", {
      id: world.id(`routine-${name}`),
      spaceId: world.id("home"),
      botId: world.id("plain"),
      userId: world.id("ann"),
      name,
      prompt: "Go",
      crons,
      timezone: "Europe/London",
      active: true,
      nextRunAt: at(9),
      createdAt: ago(3),
      updatedAt: ago(2),
      ...extra,
    });
  await routine("daily", ["0 9 * * *"]);
  await routine("second", ["0 9 * * 1"], {
    spaceId: world.id("second"),
    botId: world.id("second"),
    endsAt: at(900),
  });
  await routine("many", ["0 9 * * *", "30 14 * * *"]);
  await routine("once", ["@once"]);
  await routine("steps", ["*/7 * * * *"], { nextRunAt: at(1) });
  await routine("paused", ["0 9 * * *"], { active: false, nextRunAt: null, endsAt: at(500) });
  await routine("watching", ["0 9 * * *"], { watch: { url: "a" } });
  await routine("elsewhere", ["0 9 * * *"], { timezone: "Asia/Tokyo" });
  await routine("bobs", ["0 9 * * *"], { userId: world.id("bob"), botId: world.id("other") });
}

const call = (path, as, input, extra = {}) => ({
  call: path,
  as,
  name: `${path} ${as} ${JSON.stringify(input) ?? ""}`,
  input,
  ...extra,
});
const review = (as, extra) => [
  call("autoReview/get", as, undefined, extra),
  call("autoReview/get", as, { scope: "account" }, extra),
  call("autoReview/get", as, { scope: "space" }, extra),
];
const within = (space) => ({ headers: (world) => ({ "x-rakazo-space-id": world.id(space) }) });
const update = (as, input, extra) => call("preferences/update", as, input, extra);
/** What administrators saved for the whole server, until the next step says otherwise. */
const saved = (values) => async (world) => {
  await world.owner.query(`DELETE FROM "deployment_settings"`);
  if (values) await world.insert("deployment_settings", { updatedAt: new Date(), ...values });
};
const SHARED = {
  deploymentModelProvider: " deepseek ",
  deploymentModelId: " deepseek-flash ",
  deploymentModelCredentialCipher: "sealed",
};
const serverWide = (name, values, as = "me-none") => [
  call("me", as, undefined, { name: `me ${as} ${name}`, before: saved(values) }),
  call("autoReview/get", as, undefined, { name: `autoReview/get ${as} ${name}` }),
];
const target =
  (scope, space = "home") =>
  (world) => ({
    mode: "ask",
    expectedTarget: { scope, spaceId: world.id(space) },
  });

export const steps = [
  call("me", "ann", undefined, { before: saved(null) }),
  ..."bob cat chief unproved granted".split(" ").map((as) => call("me", as)),
  ...Object.keys(PEOPLE).flatMap((name) => [call("me", `me-${name}`), ...review(`me-${name}`)]),
  ...["me-pinned", "me-newest"].flatMap((as) => [
    call("me", as, undefined, { name: `me ${as} in its second Space`, ...within(`${as}-second`) }),
    ...review(as, within(`${as}-second`)),
  ]),
  ...serverWide("shared", SHARED),
  ...serverWide("shared, to one with a model", SHARED, "me-pinned"),
  ...serverWide("paid with credits", { ...SHARED, modelCreditsEnabled: true }),
  ...serverWide("signs in", {
    ...SHARED,
    deploymentModelProvider: "openai-codex",
    deploymentModelId: "gpt-6-luna",
  }),
  ...serverWide("own server", {
    ...SHARED,
    deploymentModelProvider: "openai-compatible",
    deploymentModelId: "x",
  }),
  ...serverWide("unknown", { ...SHARED, deploymentModelId: "x" }),
  ...serverWide("no key", { ...SHARED, deploymentModelCredentialCipher: "" }),
  ...serverWide("a default", {
    defaultModelProvider: "azure-openai-responses",
    defaultModelId: "gpt-6-luna",
  }),
  ...serverWide("half a default", { defaultModelProvider: "groq", defaultModelId: "null" }),
  ...serverWide("on this computer", { computerHost: "this-mac" }),
  ...serverWide("on an odd host", { computerHost: "odd" }),
  ...serverWide("elsewhere", {
    computerHost: "docker",
    computerProvider: "e2b",
    computerProviderCipher: "x",
  }),
  ...serverWide("elsewhere, no key", { computerProvider: "e2b" }),
  call("autoReview/set", "ann", { mode: "never" }, { before: saved(null) }),
  call("autoReview/set", "ann", { enabled: false }),
  call("autoReview/set", "ann", { skipApprovals: false, enabled: true }),
  call("autoReview/set", "ann", { mode: "never", scope: "space" }),
  call("autoReview/set", "ann", { enabled: false, scope: "space" }),
  call("autoReview/set", "ann", {}),
  call("autoReview/set", "ann", target("account"), {
    name: "autoReview/set ann expects the account",
  }),
  call("autoReview/set", "ann", target("space"), { name: "autoReview/set ann expects the Space" }),
  call("autoReview/set", "ann", target("account", "second"), {
    name: "autoReview/set ann expects another",
  }),
  call("autoReview/set", "bob", { skipApprovals: false }),
  call("autoReview/set", "bob", { enabled: true, scope: "space" }),
  call(
    "autoReview/set",
    "me-refused",
    { mode: "never" },
    {
      before: (world) =>
        world.owner.query(`UPDATE "organization" SET "allowNeverAsk" = false WHERE "id" = $1`, [
          world.id("org-me-refused"),
        ]),
    },
  ),
  call("autoReview/set", "me-refused", { mode: "auto" }),
  update("ann", {}),
  update("ann", { avatarStyle: "robot" }),
  update("ann", { chatPreferences: {} }),
  update("ann", {
    chatPreferences: { composerModelPicker: true, streamReplies: null, shortReplies: false },
  }),
  update("ann", {
    chatPreferences: {
      composerModelPicker: null,
      unifiedInbox: false,
      notificationSounds: false,
      openLinksWithoutPrompt: true,
    },
  }),
  update("ann", { locale: "id", labToggle: { feature: "calendar", enabled: true } }),
  update("ann", { labToggle: { feature: "calendar", enabled: false } }),
  update("bob", { labToggle: { feature: "board", enabled: false } }),
  update("bob", {
    labToggle: { feature: "board", enabled: true },
    chatPreferences: { streamReplies: true },
  }),
  update("bob", { labToggle: { feature: "odd", enabled: true } }),
  update("bob", { dismissChangelogIds: ["unknown", "2026-12-point-and-ask"] }),
  call("preferences/adoptTimezone", "ann", { timezone: "Europe/London" }),
  call("preferences/adoptTimezone", "ann", { timezone: "Asia/Tokyo" }),
  call("preferences/adoptTimezone", "bob", { timezone: "Mars/Base" }),
  update("ann", { timezone: "Mars/Base" }),
  update("ann", { timezone: "Europe/London", locale: "en" }),
  update("ann", {
    timezone: "America/Los_Angeles",
    labToggle: { feature: "collections", enabled: true },
    dismissChangelogIds: ["x"],
    chatPreferences: { shortReplies: true },
  }),
  update("ann", { timezone: "Asia/Kolkata" }),
  update("ann", { timezone: null }),
  update("ann", { timezone: "Asia/Tokyo" }),
  update("ann", { botAvatarSet: "birds" }),
  update("ann", { botAvatarSet: "birds" }),
  update("ann", { botAvatarSet: "odd" }),
  update("bob", { botAvatarSet: "matte", locale: "en" }),
];

export const tables = [
  "action_auto_review_preferences",
  "user_action_auto_review_preferences",
  "bots",
  "threads",
  "routines",
  "events",
];
export const queries = {
  user: `SELECT to_jsonb(u) AS row FROM "user" u WHERE u."id" LIKE $1`,
  jobs: `SELECT to_jsonb(job) - '{id,payload,random}'::text[] || jsonb_build_object('payload', job.payload::jsonb - '__rakazoLog') AS row
    FROM (SELECT task.identifier, job.id, job.key, job.run_at AT TIME ZONE 'utc' AS run_at, job.payload, job.max_attempts, job.priority, job.job_queue_id
      FROM graphile_worker._private_jobs AS job
      JOIN graphile_worker._private_tasks AS task ON task.id = job.task_id) AS job
    WHERE job.key LIKE 'routine:' || $1`,
};
