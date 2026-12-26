// Agents of other assistants and exported bots to import, with something of everything in them.

const file = (path, content) => ({
  path,
  content: typeof content === "string" ? content : JSON.stringify(content),
});
const skill = (name, description, body, more = "") =>
  `---\nname: ${name}\ndescription: ${description}\n${more}---\n${body}\n`;
const daily = (expr, tz) => ({ kind: "cron", expr, ...(tz && { tz }) });
/** Looks like a key and is none. */
const KEY = `sk-ant-${"a1B2c3D4e5".repeat(3)}`;
/** A reference to a variable. */
const refer = (name) => `$\{${name}}`;

const OPENCLAW = [
  file(".openclaw/workspace/SOUL.md", "# SOUL.md\n\nCalm. Use @deploy and @notes-old.\n"),
  file(".openclaw/workspace/IDENTITY.md", "- **Name:** Pebble\n- **Vibe:** Quiet helper\n"),
  file(".openclaw/workspace/AGENTS.md", "# AGENTS.md\n\nAsk @Deploy first.\n"),
  file(".openclaw/workspace/USER.md", "Likes tea\n"),
  file(".openclaw/workspace/MEMORY.md", "The index\n"),
  file(".openclaw/workspace/memory/2026-01-02.md", "A day\n"),
  file(".openclaw/workspace/memory/2026-01-03.md", `Kept ${KEY}\n`),
  file(
    ".openclaw/workspace/skills/deploy/SKILL.md",
    skill(
      "deploy",
      "Deploys it",
      "Run it.\n\n```sh\n./deploy.sh\n```",
      'metadata: {"openclaw":{"requires":{"bins":["git"],"env":["DEPLOY_KEY"]}}}\n',
    ),
  ),
  file(".openclaw/workspace/skills/plain/SKILL.md", skill("Plain", "Says it", "Say @deploy.")),
  file(".openclaw/workspace/skills/bad/SKILL.md", "no front matter"),
  file(".openclaw/openclaw.json", {
    agents: { defaults: { model: { primary: "openai/gpt-5.2" } } },
    models: { providers: { openai: { apiKey: refer("OPENAI_API_KEY") }, groq: { apiKey: "k" } } },
    mcp: {
      servers: {
        files: {
          url: "https://mcp.example/mcp",
          headers: { Authorization: "Bearer x", "X-A": "" },
        },
        linear: { url: "https://mcp.linear.app/mcp" },
        local: { command: "npx", args: ["-y", "@a/b@1.2.3"], env: { API_KEY: "x" } },
        plain: { url: "https://plain.example/mcp", transport: "sse" },
      },
    },
  }),
  file(".openclaw/cron/jobs.json", {
    jobs: [
      {
        ...{ id: "news", name: "News", schedule: daily("0 9 * * *", "Asia/Tokyo") },
        payload: { kind: "agentTurn", message: "/deploy then @notes-old and @Plain" },
      },
      {
        ...{ id: "often", name: "Often", schedule: { kind: "every", everyMs: 3_600_000 } },
        payload: { kind: "agentTurn", message: "Look" },
      },
      {
        ...{ id: "never", name: "Never", schedule: { kind: "at", at: "2020-01-01T00:00:00Z" } },
        payload: { kind: "agentTurn", message: "Once" },
      },
      { id: "wrong", name: "Wrong", schedule: daily("x"), payload: { kind: "agentTurn" } },
    ],
  }),
  file(".openclaw/.env", "OPENAI_API_KEY=placeholder\nGROQ_API_KEY=placeholder\n"),
];

const HERMES = [
  file(".hermes/SOUL.md", "Direct.\n"),
  file(".hermes/memories/MEMORY.md", "One\n§\nTwo\n"),
  file(".hermes/memories/USER.md", "Someone\n"),
  file(".hermes/skills/tidy/SKILL.md", skill("tidy", "Tidies", "Tidy.")),
  file(".hermes/config.yaml", {
    model: { provider: "anthropic", default: "claude-opus-5" },
    timezone: "Europe/Berlin",
    mcp_servers: { notion: { url: "https://mcp.notion.com/mcp" }, odd: { command: "uvx" } },
  }),
  file(".hermes/cron/jobs.json", {
    jobs: [{ id: "a", name: "Morning", prompt: "Sum up", schedule: daily("0 9 * * 1-5") }],
  }),
  file(".hermes/.env", "ANTHROPIC_API_KEY=placeholder\n"),
];

const event = (name, trigger, instruction = "Handle it.") => ({ name, instruction, trigger });
const grok = (bots) => [
  file("grok-bot-export.json", { format: "grok-bot-export", version: 1, bots }),
];
const GROK_BOT = {
  ...{ name: "Bramble", title: "Keeper", description: "Keeps things", instructions: "Keep them." },
  memory: [{ name: "Notes", content: "Remember" }],
  skills: [{ name: "keep", description: "Keeps", content: "Keep @keep." }],
  routines: [
    event("Hooks", "webhook"),
    event("Pulls", "github"),
    event("Support", "slack"),
    event("Mail", "email"),
    event("Elsewhere", "other", "See @keep."),
    event("Hidden", "other", `Use ${KEY}`),
    { name: "Daily", instruction: "Say hello", schedule: "0 8 * * *", timezone: "Europe/Paris" },
  ],
  mcp_servers: [
    { name: "Notion", url: "https://mcp.notion.com/mcp" },
    { name: "Vendor", url: "https://vendor.example/mcp", headers: { Authorization: "" } },
  ],
  connections: [{ name: "Google  Drive" }, { name: "x".repeat(100) }],
};

const rakazo = (bot, more = {}) => [
  file("rakazo-bot-export.json", {
    ...{ version: 1, memory: [], routines: [], leftOut: [], ...more },
    bot: { name: "Pebble", description: "", instructions: "", ...bot },
  }),
];
const RAKAZO = rakazo(
  { description: "Mine", instructions: "Look at @plain.", color: "#aabbcc", avatarSet: "matte" },
  {
    memory: [
      { path: "MEMORY.md", content: "# Pebble\n\nNote" },
      { path: "a/b.md", content: "More" },
    ],
    routines: [
      {
        ...{ name: "Twice", prompt: "Do it", timezone: "Europe/Berlin" },
        crons: ["0 9 * * *", "0 18 * * 1-5"],
      },
      { name: "Zoneless", prompt: "Do it", crons: ["0 9 * * *"], timezone: "Nowhere/None" },
      { name: "Bare", prompt: "Do it", crons: [], timezone: "UTC" },
    ],
    leftOut: ["files", "history"],
  },
);

const DOCUMENT = [
  file(
    "reply.md",
    "# Name\nPebble\n# Instructions\nBe kind. @tidy\n# Memory\nTea\n# Skills\n## tidy\nDescription: Tidies\nTidy.\n",
  ),
];

export const AGENTS = {
  openclaw: OPENCLAW,
  hermes: HERMES,
  "grok bot": grok([GROK_BOT]),
  "rakazo bot": RAKAZO,
  document: DOCUMENT,
};
export const NOTHING = [file("notes.md", "")];
export { file, GROK_BOT, grok, rakazo, skill };
