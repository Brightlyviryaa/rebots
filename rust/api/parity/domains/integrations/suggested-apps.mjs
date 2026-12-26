// The apps that a new bot suggests, and what follows in a chat once someone connected one. The
// providers are the fake proxy's.
import {
  account,
  requests as asked,
  enter,
  forget,
  SETTINGS as settings,
} from "../../app-providers.mjs";
import { text } from "../../blocks.mjs";
import * as shared from "../../chats.mjs";
import { configured, ofOrganization } from "../../integrations.mjs";
import { ago } from "../../world.mjs";

export { settings };

const { bot, chats, run, said } = shared;
const choice = {
  kind: "choice",
  question: "What first?",
  options: [{ id: "day", letter: "A", label: "Day" }],
};
const app = (provider, extra) => ({
  ...{ kind: "app_connect", connectorId: "composio", provider, name: provider },
  ...{ description: "", logo: null, status: "pending", ...extra },
});
const asking = { messages: [bot(choice, { botId: null })] };
/** Cards of a run that `ann`'s message started. */
const carded = (...blocks) => ({
  messages: [said("ann", text("Hi")), bot(blocks, { run: "run" })],
  runs: { run: run("completed", { source: 0 }) },
});
const both = [app("gmail"), app("Google Mail", { connectorId: undefined })];
const ALL = {
  ...Object.fromEntries(
    ["all", "docs", "two", "one", "none", "late"].map((name) => [name, asking]),
  ),
  composio: carded(...both, app("gmail", { connectorId: "pipedream" }), app("slack")),
  "by its name": carded(...both),
  ended: carded(...both),
  "in capitals": carded(app("GMAIL")),
  pipedream: carded(app("gmail", { connectorId: "pipedream" }), app("gmail")),
  digitalocean: carded(app("github", { connectorId: "digitalocean" })),
  "of the organization": (_, world) =>
    carded(app("gmail", { organizationConnectionId: world.id("shared") }), app("gmail")),
};
const home = chats({ space: "home", owner: "ann", all: ALL });

export async function seed(world) {
  const sealed = await home.seed(world);
  enter(world, "ann", "org:org");
  await world.insert("connections", {
    ...{ id: world.id("shared"), connectorId: "composio", provider: "Gmail", displayName: "Team" },
    ...{ status: "connected", updatedAt: ago(1), ...ofOrganization(world) },
  });
  await world.seal(sealed);
}

const choose = (name, optionId, extra) =>
  home.step("onboarding/choose", name, () => ({ optionId }), { name: optionId, ...extra });
const connected = (name, provider, { connectorId = "composio", more, ...extra } = {}) =>
  home.step(
    "onboarding/appConnected",
    name,
    (world) => ({
      ...{ provider, connectorId, messageId: home.part(world, name, 1) },
      ...more?.(world),
    }),
    { name: `${provider} at ${connectorId}`, ...extra },
  );
const REFUSED = { provider: "composio", apiKey: "bad" };
const NO_ONE = { provider: "pipedream", clientId: "refused", clientSecret: "s", projectId: "p" };
const without = (...configs) => ({
  each: async (world) => {
    for (const config of configs) await configured(config.provider, config)(world);
  },
  leaves: async (world) => {
    for (const { provider } of configs) await configured(provider)(world);
  },
});
const ofOrg = (world) => ({ organizationConnectionId: world.id("shared") });

export const steps = [
  choose("all", "day", {
    before: (world) => account(world, "composio", "ann", "slack"),
  }),
  choose("all", "day", { name: "again" }),
  choose("docs", "research"),
  choose("two", "inbox", without(REFUSED)),
  choose("one", "research", without(REFUSED, NO_ONE)),
  choose("none", "everything", without(REFUSED, NO_ONE)),
  connected("composio", "gmail"),
  connected("composio", "slack"),
  connected("composio", "nothing"),
  connected("composio", "gmail", { connectorId: "nobody" }),
  connected("composio", "gmail", {
    name: "with an account",
    before: (world) => account(world, "composio", "ann", "gmail"),
  }),
  connected("by its name", "Google Mail", { connectorId: undefined }),
  connected("ended", " gmail ", {
    name: "whose account ended",
    before: (world) => {
      forget(world, "composio", "ann", "gmail");
      account(world, "composio", "ann", "gmail", { status: "EXPIRED" });
    },
  }),
  connected("ended", "gmail", { name: "that cannot be asked for", ...without(REFUSED) }),
  connected("in capitals", "GMail", {
    before: (world) => account(world, "composio", "ann", "gmail"),
  }),
  connected("pipedream", "gmail", {
    connectorId: "pipedream",
    before: (world) => account(world, "pipedream", "ann", "gmail"),
  }),
  connected("digitalocean", "github", {
    connectorId: "digitalocean",
    before: (world) => account(world, "digitalocean", "ann", "github"),
  }),
  connected("of the organization", "slack", { more: ofOrg }),
  connected("of the organization", "gmail", { more: ofOrg }),
  connected("of the organization", "gmail", { name: "own" }),
];
export const { tables, queries } = shared;
export const requests = (world) => [asked(world), shared.requests?.(world)];
