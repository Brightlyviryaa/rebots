// Chat apps that the environment connects, beside those that administrators do.
import { askedOf } from "../../chat-apps.mjs";
import { within } from "../../integrations.mjs";
import { ago } from "../../world.mjs";
import { stored } from "../vault.mjs";

const SECRET = Buffer.from("a secret of thirty-two characters").toString("base64");
/** The bot that answers the server's channels. There is one, so each world has it in turn. */
const CHANNELS = "parity-channel-bot";

export const settings = {
  ...{ SENDBLUE_API_KEY_ID: "id", SENDBLUE_API_SECRET: "secret", SENDBLUE_SIGNING_SECRET: "s" },
  SENDBLUE_PHONE_NUMBER: " (555) 0100 ",
  ...{ SLACK_BOT_TOKEN: "xoxb-one", SLACK_SIGNING_SECRET: "signing" },
  ...{ TEAMS_APP_ID: "app", TEAMS_APP_PASSWORD: "password", TEAMS_APP_TENANT_ID: "tenant" },
  ...{ WHATSAPP_ACCESS_TOKEN: "token", WHATSAPP_PHONE_NUMBER_ID: "1", WHATSAPP_APP_SECRET: "s" },
  ...{ WHATSAPP_VERIFY_TOKEN: "verify", WHATSAPP_API_URL: "https://graph.example/v21" },
  ...{ TELEGRAM_BOT_TOKEN: "platform-named", TELEGRAM_WEBHOOK_SECRET_TOKEN: "secret" },
  ...{ TELEGRAM_BOT_TOKEN_B2: "platform-other", TELEGRAM_WEBHOOK_SECRET_TOKEN_B2: "secret" },
  ...{ TELEGRAM_BOT_TOKEN_A: "platform-refused", TELEGRAM_WEBHOOK_SECRET_TOKEN_A: "secret" },
  ...{ TELEGRAM_BOT_TOKEN_SAME: "platform-named", TELEGRAM_WEBHOOK_SECRET_TOKEN_SAME: "secret" },
  ...{ TELEGRAM_BOT_TOKEN_HALF: "platform-spaced", TELEGRAM_BOT_TOKEN_low: "platform-spaced" },
  ...{ TELEGRAM_GROUPS: "ON", TELEGRAM_BUSINESS_MODE: "0" },
  ...{ LARK_APP_ID: "app", LARK_APP_SECRET: "secret", LARK_VERIFICATION_TOKEN: "token" },
  LARK_DOMAIN: "Lark",
  ...{ LINQ_API_KEY: "key", LINQ_SIGNING_SECRET: "secret", LINQ_PHONE_NUMBER: "+1 555 000 8888" },
  ...{ LINQ_WHATSAPP_API_KEY: "key", LINQ_WHATSAPP_SIGNING_SECRET: SECRET },
  ...{ LINQ_WHATSAPP_PHONE_NUMBER: "+33155500001", LINQ_WHATSAPP_ALLOWED_MARKETS: "eea br" },
  TEAM_CHAT_BOT_ID: ` ${CHANNELS} `,
};

const having = (...apps) =>
  async function each(world) {
    await world.owner.query(`DELETE FROM "bots" WHERE "id" = $1`, [CHANNELS]);
    await world.insert("bots", {
      ...{ id: CHANNELS, spaceId: world.id("home"), userId: world.id("ann"), name: "Channels" },
      ...{ color: "#336699", createdAt: ago(3), updatedAt: ago(1) },
    });
    await world.owner.query(
      `DELETE FROM "integration_provider_configs" WHERE "id" LIKE 'messaging-%'`,
    );
    for (const app of apps) {
      const id = `messaging-${app.provider}`;
      const text = JSON.stringify({ enabled: true, ...app });
      await world.insert("integration_provider_configs", {
        ...{ id, updatedAt: ago(1), ciphertext: stored(text, `integration-provider:${id}`) },
      });
    }
  };
const LINQ = {
  ...{ provider: "linq", apiKey: "key", signingSecret: "signing" },
  phoneNumber: "+15550001111",
};
const TELEGRAM = { provider: "telegram", botToken: "platform-longest", webhookSecret: "secret" };

export async function seed(world) {
  await world.person("chief");
  await world.insert("member", {
    ...{ id: world.id("org-chief"), organizationId: world.id("org"), userId: world.id("chief") },
    ...{ role: "member", createdAt: ago(1) },
  });
  await world.session("chief", "chief", "org");
  await world.bot("own", "ann");
  await world.bot("own-2", "ann");
  await world.bot("own-archived", "ann", "home", { archivedAt: ago(1) });
  await world.bot("bobs", "bob");
  await world.insert("messaging_installations", {
    ...{ id: world.id("place"), provider: "slack", workspaceId: world.id("team") },
    ...{ workspaceName: "Workspace", ciphertext: "nothing", updatedAt: ago(1) },
    ...{ spaceId: world.id("home"), userId: world.id("ann"), botId: world.id("own-2") },
  });
  const room = (name, bot, provider, extra = {}) =>
    world.insert("external_conversations", {
      ...{ id: world.id(`room-${name}`), provider, workspaceId: world.id("team") },
      ...{ externalKey: world.id(name), conversationId: name, updatedAt: ago(1) },
      ...{ participantNames: [], automatedSenderPolicies: {} },
      ...{ spaceId: world.id("home"), botId: world.id(bot), userId: world.id("ann"), ...extra },
    });
  await room("one", "own", "slack");
  await room("two", "own", "slack");
  await room("three", "own-2", "slack", { externalKey: `${world.id("place")}:C3` });
  await room("four", "own", "teams");
  await room("five", "own-archived", "teams");
  await room("six", "own", "discord");
  await room("seven", "bobs", "teams");
  await room("eight", "own", "telegram-b2");
  await world.insert("messaging_identities", {
    ...{ id: world.id("linked"), provider: "telegram-b2", address: world.id("address") },
    ...{ userId: world.id("ann"), botId: world.id("own"), spaceId: world.id("home") },
    ...{ createdAt: ago(1), updatedAt: ago(1), verifiedAt: ago(1) },
  });
}

const call = (name, input, { as = "ann", label = "", apps = [], ...more } = {}) => ({
  call: `messaging/${name}`,
  name: [name, as, typeof input === "function" ? "" : JSON.stringify(input), label].join(" "),
  as,
  ...(input && { input }),
  ...{ each: having(...apps), rereads: true, ...more },
});
const all = (extra) => [
  call("status", undefined, extra),
  call("status", undefined, { ...extra, as: "bob" }),
  call("status", { includeLinkableBots: true }, { ...extra, as: "chief" }),
  call("deployment/list", undefined, { ...extra, as: "chief" }),
];

export const steps = [
  ...all(),
  call("status", undefined, { headers: within("away") }),
  ...all({ apps: [LINQ], label: "with a line" }),
  ...all({ apps: [{ ...LINQ, enabled: false }], label: "with a paused line" }),
  ...all({ apps: [{ ...LINQ, phoneNumber: "1" }], label: "with an unreadable line" }),
  ...all({ apps: [TELEGRAM], label: "with a bot" }),
  call("personal/prepare", { provider: "linq" }),
  call("personal/list"),
  call("installations/list"),
  call(
    "deployment/save",
    { provider: "teams", config: { appId: "a", appPassword: "b", appTenantId: "c" } },
    { as: "chief" },
  ),
  call("deployment/setEnabled", { provider: "teams", enabled: false }, { as: "chief" }),
  call("deployment/remove", { provider: "teams" }, { as: "chief" }),
  {
    ...call("status", undefined, { label: "at the end" }),
    async after(world) {
      await having()(world);
      await world.owner.query(`DELETE FROM "bots" WHERE "id" = $1`, [CHANNELS]);
    },
  },
];

export const requests = askedOf;
