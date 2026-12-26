// Bots made of agents and templates whose servers and apps a provider here connects. The providers
// are the fake proxy's.
import { AGENTS, file, GROK_BOT, grok } from "../../agents.mjs";
import { account, requests as asked, enter, SETTINGS as settings } from "../../app-providers.mjs";
import { configured } from "../../integrations.mjs";

export { settings };

const REFUSED = { provider: "composio", apiKey: "bad" };
const NO_ONE = { provider: "pipedream", clientId: "refused", clientSecret: "s", projectId: "p" };
const NO_GATEWAY = { provider: "digitalocean", token: "bad" };
/** Both providers with that app refuse whoever asks. */
const down = {
  each: async (world) => {
    for (const config of [REFUSED, NO_ONE, NO_GATEWAY])
      await configured(config.provider, config)(world);
  },
  leaves: async (world) => {
    for (const { provider } of [REFUSED, NO_ONE, NO_GATEWAY]) await configured(provider)(world);
  },
};
const NOTION = "https://mcp.notion.com/mcp";
const servers = (mcp_servers) => grok([{ ...GROK_BOT, routines: [], mcp_servers }]);
const FILES = {
  ...AGENTS,
  "an app": servers([{ name: "Notes", url: NOTION }]),
  "one app twice": servers([
    { name: "Notes", url: NOTION },
    { name: "Notion", url: `${NOTION}/` },
    { name: "Linear", url: "https://mcp.linear.app/mcp" },
  ]),
  "an app with a key": servers([{ name: "N", url: NOTION, headers: { Authorization: "k" } }]),
  "an app that needs a client": servers([
    { name: "Mail", url: "https://gmailmcp.googleapis.com/mcp/v1" },
  ]),
  "an app by device": servers([{ name: "Code", url: "https://api.githubcopilot.com/mcp/" }]),
  "one of Hermes": [
    file(".hermes/SOUL.md", "Direct."),
    file(".hermes/config.yaml", {
      mcp_servers: {
        notion: { url: NOTION },
        linear: { url: "https://mcp.linear.app/mcp" },
        other: { url: "https://other.example/mcp" },
      },
    }),
  ],
};

export async function seed(world) {
  for (const person of ["maker", "user"]) await world.person(person);
  await world.organization("strict", { maker: "member", user: "member" });
  await world.space("only", "strict", ["maker", "user"], { isDefault: true });
  await world.owner.query(`UPDATE "organization" SET "allowPersonalMcp" = false WHERE "id" = $1`, [
    world.id("strict"),
  ]);
  for (const person of ["maker", "user"]) await world.session(person, person, "strict");
  enter(world, "ann", "bob", "maker in only", "user in only", "org:org", "org:strict");
  account(world, "composio", "ann", "gmail");
  account(world, "composio", "user in only", "notion");
}

const drawn = /(?<="color":")#[0-9A-F]{6}(?=")/g;
const importing = (as, name, extra = {}) => [
  {
    ...{ call: "bots/importPreview", name: `importPreview ${as} ${name}`, as },
    input: { files: FILES[name] },
    save: (world, plan) => {
      world.saved.plan = plan;
    },
    ...extra,
  },
  {
    ...{ call: "bots/importCreate", name: `importCreate ${as} ${name}`, as, drawn },
    input: ({ saved: { plan } }) => ({
      ...{ files: FILES[name], name: "Imported" },
      selection: {
        ...{ instructions: [], memory: [], skills: [] },
        mcpServers: plan.mcpServers
          .filter(({ status }) => status.kind !== "unsupported")
          .map(({ id }) => id),
      },
    }),
    ...extra,
  },
];
const template = (as, templateId, extra = {}) => ({
  ...{ call: "bots/createFromTemplate", name: `${templateId} ${as}`, as, drawn },
  input: { templateId, version: 1 },
  ...extra,
});
const TEMPLATES = ["morning-briefing", "inbox-triage", "pr-reviewer", "topic-watch"];

export const steps = [
  ...Object.keys(FILES).flatMap((name) =>
    ["ann", "maker", "user"].flatMap((as) => importing(as, name)),
  ),
  ...["an app", "one of Hermes"].flatMap((name) =>
    ["ann", "maker"].flatMap((as) => importing(as, name, down)),
  ),
  {
    ...{ call: "bots/importMany", name: "importMany maker", as: "maker", drawn },
    input: {
      agents: Object.entries(FILES).map(([name, files]) => ({ importKey: `many ${name}`, files })),
    },
  },
  ...TEMPLATES.flatMap((id) => ["ann", "maker"].map((as) => template(as, id))),
  template("bob", "morning-briefing", down),
  template("bob", "inbox-triage"),
];

export const tables = ["mcp_servers", "secrets", "agent_imports", "agent_skills", "routines"];
export const queries = {
  messages: `SELECT to_jsonb(said) - 'searchTokens' AS row FROM "messages" AS said
    JOIN "threads" AS chat ON chat."id" = said."threadId" WHERE chat."spaceId" LIKE $1`,
  given: `SELECT to_jsonb(given) AS row FROM "bot_mcp_servers" AS given WHERE given."spaceId" LIKE $1`,
};
export const requests = (world) => [asked(world), world.open("message", "blocks")];
