// Chat apps that administrators connect for everyone, and where people then write to the bots.
import { askedOf } from "../../chat-apps.mjs";
import { ago } from "../../world.mjs";
import { opened, stored } from "../vault.mjs";

const json = (value) => JSON.stringify(value);
const SECRET = Buffer.from("a secret of thirty-two characters").toString("base64");
/** What each app needs, in the order in which they are listed. */
const NEEDED = {
  slack: { botToken: "xoxb", signingSecret: "signing" },
  teams: { appId: "app", appPassword: "password", appTenantId: "tenant" },
  telegram: { botToken: "named", webhookSecret: "secret" },
  "linq-whatsapp": {
    ...{ apiKey: "key", signingSecret: SECRET, phoneNumber: "+33155500001" },
    allowedMarkets: "EEA",
  },
  whatsapp: {
    accessToken: "token",
    phoneNumberId: "1",
    appSecret: "secret",
    verifyToken: "verify",
  },
  linq: { apiKey: "key", signingSecret: "signing", phoneNumber: "+15550008888" },
  sendblue: {
    ...{ apiKeyId: "id", apiSecret: "secret", signingSecret: "signing" },
    phoneNumber: "+15550009999",
  },
  lark: { appId: "app", appSecret: "secret", verificationToken: "token" },
};
const ALL = Object.keys(NEEDED);
/** All that can be said of an app. */
const FULL = {
  telegram: { groups: true, businessMode: "on" },
  "linq-whatsapp": {
    ...{ previousSigningSecret: `whsec_${SECRET}`, allowedMarkets: ["br", " TR ", "BR"] },
    ...{ allowedRecipients: "+33 1 55 50 00 02, +33155500002", baseUrl: "https://linq.example/v3" },
  },
  whatsapp: { botUsername: " bot " },
  linq: { baseUrl: " https://linq.example " },
  lark: { encryptKey: "key", domain: "lark" },
};
/** What cannot be opened, as it was sealed for something else. */
const FOREIGN = stored("{}", "another");
const row = (provider) => `messaging-${provider}`;
const record = (provider) => `integration-provider:${row(provider)}`;

/** What the whole server has for each world's request: these apps, sealed or as they are here. */
const having = (apps) => async (world) => {
  await world.owner.query(
    `DELETE FROM "integration_provider_configs" WHERE "id" LIKE 'messaging-%'`,
  );
  for (const [provider, config] of Object.entries(apps)) {
    const own = { provider, enabled: true, ...NEEDED[provider], ...config };
    if (provider === "telegram" && config?.botToken !== null)
      own.botToken = world.id(`token-${config?.botToken ?? "named"}`);
    const text = typeof config === "string" ? config : json(own);
    await world.insert("integration_provider_configs", {
      ...{ id: row(provider), updatedAt: ago(1) },
      ciphertext: text.startsWith("raw:") ? text.slice(4) : stored(text, record(provider)),
    });
  }
};
/** Keeps what is saved after it. */
async function leaves(world) {
  const { rows } = await world.owner.query(
    `SELECT "id", "ciphertext", "updatedAt" > now() - interval '10 minutes' AS "isNew"
     FROM "integration_provider_configs" WHERE "id" LIKE 'messaging-%' ORDER BY "id"`,
  );
  const readable = ({ id, ciphertext }) => {
    if (ciphertext === "nothing") return ciphertext;
    if (ciphertext === FOREIGN) return "of another";
    return opened(ciphertext, `integration-provider:${id}`).replaceAll(world.tag, "world");
  };
  world.left.push(rows.map((saved) => [saved.id, saved.isNew, readable(saved)]));
}

export async function seed(world) {
  for (const [name, extra] of Object.entries({
    chief: {},
    let: { canManageMessaging: true },
    unproven: { canManageMessaging: true, emailVerified: false },
  })) {
    await world.person(name, extra);
    await world.insert("member", {
      ...{ id: world.id(`org-${name}`), organizationId: world.id("org"), userId: world.id(name) },
      ...{ role: "member", createdAt: ago(1) },
    });
    await world.session(name, name, "org");
  }
  await world.bot("own", "chief");
  world.left = [];
}

const NONE = {};
const call = (name, input, { as = "chief", apps = NONE, label = "", ...more } = {}) => ({
  call: `messaging/${name}`,
  name: [name, as, typeof input === "function" ? "" : json(input), label].join(" ").slice(0, 200),
  as,
  ...(input && { input }),
  ...{ each: having(apps), leaves, ...more },
});
const list = (extra) => call("deployment/list", undefined, { rereads: true, ...extra });
const status = (extra) => call("status", undefined, { rereads: true, unordered: true, ...extra });
const save = (provider, config, extra) =>
  call("deployment/save", { provider, config }, { serverWide: true, ...extra });
const turn = (provider, enabled, extra) =>
  call("deployment/setEnabled", { provider, enabled }, extra);
const remove = (provider, extra) => call("deployment/remove", { provider }, extra);
const each = (apps) => Object.fromEntries(apps.map((app) => [app, {}]));

/** Settings that say too little or something else, by app. */
const WRONG = [
  ["slack", { botToken: "" }],
  ["slack", { botToken: "  " }],
  ["slack", { botToken: 5 }],
  ["slack", { botToken: null }],
  ["slack", { botToken: "x".repeat(16_385) }],
  ["slack", { enabled: "yes" }],
  ["teams", { appTenantId: [] }],
  ["telegram", { groups: "yes" }],
  ["telegram", { businessMode: null }],
  ["linq-whatsapp", { signingSecret: "not base64!" }],
  ["linq-whatsapp", { previousSigningSecret: "" }],
  ["linq-whatsapp", { previousSigningSecret: "not base64!" }],
  ["linq-whatsapp", { allowedMarkets: "US" }],
  ["linq-whatsapp", { allowedMarkets: "" }],
  ["linq-whatsapp", { allowedMarkets: 5 }],
  ["linq-whatsapp", { allowedMarkets: ["EEA", 5] }],
  ["linq-whatsapp", { allowedRecipients: "" }],
  ["linq-whatsapp", { allowedRecipients: "5" }],
  ["linq-whatsapp", { allowedRecipients: [] }],
  ["linq-whatsapp", { allowedRecipients: ["+33155500002", "x"] }],
  ["linq-whatsapp", { baseUrl: "http://linq.example" }],
  ["linq-whatsapp", { phoneNumber: "+3315550000100000" }],
  ["whatsapp", { botUsername: 5 }],
  ["whatsapp", { botUsername: "x".repeat(16_385) }],
  ["linq", { baseUrl: "linq.example" }],
  ["linq", { baseUrl: "" }],
  ["linq", { baseUrl: "HTTPS://linq.example" }],
  ["linq", { phoneNumber: "15550008888" }],
  ["lark", { domain: "other" }],
  ["lark", { domain: "" }],
  ["lark", { encryptKey: null }],
];
/** Settings that are taken all the same. */
const TAKEN = [
  ["slack", { more: "unknown" }],
  ["slack", { provider: "lark" }],
  ["slack", { enabled: false }],
  ["slack", { botToken: "\u00a0spaced\ufeff" }],
  ["telegram", { groups: "off", businessMode: false }],
  ["linq-whatsapp", { allowedMarkets: ["EEA", ""] }],
  ["linq-whatsapp", { allowedMarkets: "tr;br\teea" }],
  ["linq-whatsapp", { allowedRecipients: "+33 (1) 55-50.00 02\n+33155500003" }],
  ["linq", { baseUrl: "https://linq.example/a\tb" }],
  ["linq", { baseUrl: "https:linq.example" }],
  ["linq", { phoneNumber: "+1 (555) 000-8888" }],
  ["whatsapp", { botUsername: "" }],
  ["sendblue", { phoneNumber: "anything" }],
  ["lark", { encryptKey: "", domain: "feishu" }],
];
const UNREADABLE = {
  "no JSON": "{",
  blank: "",
  "a list": "[]",
  "a text": '"text"',
  nothing: "null",
  "another app": json({ provider: "teams", enabled: true, ...NEEDED.teams }),
  "too little": json({ provider: "slack", enabled: true }),
  "not sealed": "raw:nothing",
  "sealed for another": `raw:${FOREIGN}`,
};
const TOKENS = [
  ...["named", "other", "spaced", "short", "long", "longest", "digit", "accent", "empty"],
  ...["spaces", "numbered", "nameless", "nobody", "resultless", "worded", "refused", "quiet"],
  ...["late", "moved", "html", "blank", "gone", "huge", "cut", "list", "null", "text", "down"],
  ...["created", "marked"],
];

export const steps = [
  ...["let", "unproven", "ann", "chief"].flatMap((as) => [
    list({ as }),
    status({ as }),
    save("slack", NEEDED.slack, { as }),
    turn("slack", false, { as, apps: each(["slack"]) }),
    remove("slack", { as, apps: each(["slack"]) }),
  ]),
  ...ALL.flatMap((app) => [
    save(app, NEEDED[app]),
    ...(FULL[app] ? [save(app, { ...NEEDED[app], ...FULL[app] })] : []),
    save(app, {}),
    save(app, {}, { apps: each([app]), label: "over the same" }),
    list({ apps: { [app]: FULL[app] }, label: app }),
    list({ apps: { [app]: { enabled: false } }, label: `${app} off` }),
    status({ apps: { [app]: FULL[app] }, label: app }),
    status({ apps: { [app]: { enabled: false } }, label: `${app} off` }),
    turn(app, false, { apps: each([app]) }),
    turn(app, true, { apps: each([app]) }),
    turn(app, true, { apps: { [app]: { enabled: false } }, label: "again" }),
    turn(app, false),
    remove(app, { apps: each(ALL) }),
    remove(app),
  ]),
  ...WRONG.map(([app, config]) => save(app, { ...NEEDED[app], ...config })),
  ...TAKEN.map(([app, config]) => save(app, { ...NEEDED[app], ...config })),
  // What is not said stays as it was.
  save("lark", { appId: "new" }, { apps: { lark: FULL.lark } }),
  save("lark", { encryptKey: "" }, { apps: { lark: FULL.lark } }),
  save("telegram", { groups: "off" }, { apps: { telegram: { groups: true } } }),
  save("slack", { signingSecret: "new" }, { apps: { slack: { enabled: false } } }),
  save("slack", { signingSecret: "" }, { apps: each(["slack"]) }),
  save(" slack ", NEEDED.slack),
  ...["discord", "photon", "SLACK", "__proto__", "constructor"].flatMap((app) => [
    save(app, {}),
    turn(app, true),
    remove(app),
  ]),
  call("deployment/save", { provider: "slack", config: [] }),
  call("deployment/save", { provider: "", config: {} }),
  call("deployment/setEnabled", { provider: "slack", enabled: "yes" }),

  ...Object.entries(UNREADABLE).flatMap(([label, text]) => {
    const apps = { slack: text, linq: {} };
    return [
      list({ apps, label }),
      status({ apps, label }),
      save("slack", { botToken: "new" }, { apps, label }),
      save("slack", NEEDED.slack, { apps, label }),
      turn("slack", false, { apps, label }),
      remove("slack", { apps, label }),
    ];
  }),
  list({ apps: each(ALL), label: "all" }),
  status({ apps: each(ALL), label: "all" }),
  status({ apps: each(ALL), as: "ann", label: "all" }),
  list({ apps: { ...each(ALL), linq: { enabled: false } }, label: "all but one" }),
  status({ apps: { ...each(ALL), linq: { enabled: false } }, label: "all but one" }),
  ...TOKENS.map((botToken) => status({ apps: { telegram: { botToken } }, label: botToken })),
  // Telegram is not asked again for a while, unless the settings changed.
  ...["other", "other", "refused", "refused", "other"].map((botToken) =>
    status({ apps: { telegram: { botToken } }, label: `${botToken} again` }),
  ),
  status({ apps: { telegram: { botToken: "other", groups: true } }, label: "with groups" }),
  status({ label: "without" }),
  status({ apps: { telegram: { botToken: "other", groups: true } }, label: "with groups again" }),
  call("personal/prepare", { provider: "linq" }, { as: "ann" }),
  { ...status({ label: "at the end" }), after: (world) => having(NONE)(world) },
];

export const queries = {
  events: `SELECT jsonb_build_object('type', "type", 'metadata', "metadata") AS row
    FROM "security_events" WHERE "userId" LIKE $1`,
};
export const requests = (world) => [askedOf(world), world.left];
