// Random agents of other assistants, made of parts that mean something to a reader of them.

const below = (most) => Math.floor(Math.random() * most);
export const pick = (items) => items[below(items.length)];
const chance = (one) => below(one) === 0;
const several = (most, make) => Array.from({ length: below(most + 1) }, make);

const KEY = `sk-ant-${"a1B2c3D4e5".repeat(3)}`;
const WORDS = [
  ...[
    "Deploy",
    "deploy",
    "notes",
    "Notes!",
    "a",
    "é",
    "ß",
    "İ",
    "😀",
    "x_y",
    "Ünï cödé",
    "ﬁle",
    "§",
  ],
  ...["MEMORY.md", "HEARTBEAT.md", "memory/YYYY-MM-DD.md", "true", "12", "1.5", "null", "~", "no"],
  ...[
    "name:",
    "description:",
    "**Description:** x",
    "- item",
    "`code`",
    "@deploy",
    "$HOME",
    "#",
    "##",
  ],
  ...[
    "one two",
    "a\u2028b",
    "a\u0085b",
    "\u00a0",
    "\ufeff",
    "x".repeat(90),
    KEY,
    "bearer abc",
    "(hint)",
  ],
];
const word = () => pick(WORDS);
const words = () => several(4, word).join(pick([" ", " ", "  ", "\t"]));
const BREAKS = ["\n", "\n", "\n", "\n\n", "\r\n", "\r", "\u2028"];
const lines = (make, most = 8) => several(most, () => make() + pick(BREAKS)).join("");

const FENCES = [
  "```",
  "````",
  "~~~",
  "~~~~",
  "   ```",
  "    ```",
  "```sh",
  "``` python",
  "~~~ bash",
  "```js",
];
const BODY = [
  words,
  words,
  () => pick(FENCES),
  () => pick(["#!/bin/sh", "  #!x", "#! /x", "[a](scripts/a.py)", "`references/x.md`", "./run.sh"]),
  () =>
    `${pick(["#", "##", "##", "## ", "###", "#\t"])} ${words()}${pick(["", " ##", "#", " # "])}`,
  () => pick(["---", "", " ", "§", " § ", "{", "}"]),
];
const body = (most) => lines(() => pick(BODY)(), most);

/** A value as someone writes it in a YAML or JSON5 file. */
const yamlText = () =>
  pick([
    words(),
    words(),
    JSON.stringify(words()),
    `'${words().replaceAll("'", "")}'`,
    "|",
    ">-",
    "",
  ]);
const FRONT = [
  () => `name: ${yamlText()}`,
  () => `${pick(['"name"', "'name'", "name "])}: ${yamlText()} # x`,
  () => "name:\n  deploy it\n  now",
  () => "name: |\n  deploy\n\n  it",
  () => "name: >\n\tdeploy",
  () => "name: # comment\n\n  # x\n  deploy",
  () => `description: ${yamlText()}`,
  () => `description: ${yamlText()}`,
  () => `version: ${word()}`,
  () => `os: ${pick(["linux", "[darwin]", "[macos, Linux]", "[[linux]]", "[]", "[1]"])}`,
  () => `platforms: ${pick(["[macos]", "[linux]", "macos", "[windows, macos]"])}`,
  () =>
    `prerequisites:\n  commands: ${pick(["[git, git, ' ']", "git", "{git: 1}", "[{name: git}]"])}`,
  () => `required_environment_variables: ${pick(["[A_KEY]", "[{name: A_KEY}, {x: 1}]", "A_KEY"])}`,
  () =>
    `metadata: ${pick([
      '{"openclaw":{"requires":{"bins":["ffmpeg"],"env":["A"],"anyBins":["b","ffmpeg"]}}}',
      '{"openclaw":{"os":["darwin"]}}',
      '{"openclaw":{"os":["linux","darwin"],"requires":{"config":["x.y"]}}}',
      '{"hermes":{"requires_toolsets":["web", 1]}}',
      '"{\\"openclaw\\":{}}"',
      "\n  hermes:\n    requires_toolsets: [web]",
    ])}`,
  () =>
    pick(["allowed-tools: [a, b]", "- x", "a: [", "&a x: *a", "disable-model-invocation: true"]),
];
const skill = () => {
  const front = pick([
    () => several(5, () => pick(FRONT)()),
    () => [
      pick(FRONT.slice(0, 6))(),
      `description: ${yamlText()}`,
      ...several(3, () => pick(FRONT)()),
    ],
    () => ["name: deploy", "description: Deploys", ...several(3, () => pick(FRONT)())],
  ])();
  const text = `---\n${front.join("\n")}\n---\n${body(6)}`;
  return pick([text, text, text, text.replaceAll("\n", "\r\n"), `\ufeff${text}`, body(4)]);
};

const document = () => {
  const section = () =>
    pick(["name", "Instructions", "MEMORY", "skills", "skills", "memory", "other"]);
  const more = several(7, () =>
    pick([
      () => `#${pick([" ", "  ", "\t", ""])}${section()}${pick(["", " ", " #"])}\n${body(6)}`,
      () =>
        `## ${words()}\n${pick(["", "Description: ", "**Description**: ", "*description:* "])}${body(5)}`,
      () => body(3),
    ])(),
  ).join("");
  const parts = `# ${pick(["Name", "instructions", "skills"])}\n${more}`;
  const fence = pick(["", "", "```", "````markdown", "~~~ md", "``` a b"]);
  const text = fence
    ? `${words()}\n${fence}\n${parts}\n${pick([fence.slice(0, 3), "````", ""])}\n${words()}`
    : parts;
  return { files: [[pick(["reply.md", "a/b.md", "a/b.md", "SOUL.md", "agent.md"]), text]] };
};

const SKILL_FOLDERS = [
  "skills/deploy",
  "skills/a/b",
  ".agents/skills/deploy",
  "skills/Tools",
  "skills",
];
const skillFiles = () => several(3, () => [`${pick(SKILL_FOLDERS)}/SKILL.md`, skill()]);
const siblings = (files) =>
  files
    .map(([path]) => path.replace(/^.*?(?=skills\/|\.agents\/)/, ""))
    .filter((path) => path.endsWith("SKILL.md") && chance(2))
    .map((path) => [
      path,
      several(3, () => pick(["scripts/run.py", "references/x.md", "LICENSE", "a.png"])),
    ]);

export const ADDRESSES = [
  "https://api.openai.com/v1",
  "https://api.anthropic.com",
  "https://openrouter.ai/api/v1",
  "https://proxy.example/v1",
];
const PROVIDERS = [
  "openai",
  "Anthropic",
  "claude",
  "google",
  "gemini",
  "openrouter",
  "x-ai",
  "zai",
  "nobody",
  " groq ",
];
const NAMES = [
  "OPENAI_API_KEY",
  "ANTHROPIC_API_KEY",
  "GEMINI_API_KEY",
  "GOOGLE_API_KEY",
  "OPENAI_BASE_URL",
  "MY_KEY",
  "OTHER",
  "TELEGRAM_TOKEN",
];
/** A reference to a variable, as both assistants write it. */
const refer = (name) => `$\{${name}}`;
const secret = () =>
  pick([
    "key",
    "",
    " ",
    refer("MY_KEY"),
    `a${refer("OTHER")}b`,
    refer("NOPE"),
    refer("1X") + refer("MY_KEY"),
    `$\{${refer("OTHER")}`,
    5,
    null,
    { source: "env", id: pick(["MY_KEY", "NOPE", "OTHER"]) },
    { source: "file", id: "x" },
    {},
  ]);
const address = () => pick([undefined, undefined, "", " ", ...ADDRESSES, `${ADDRESSES[0]}/`, 4]);
const model = () =>
  pick([
    "openai/gpt-5.2",
    "claude/claude-opus-5",
    "nobody/x",
    "openrouter/a/b",
    "/x",
    "x/",
    "",
    " a/b ",
    1,
    { primary: "openai/gpt-5.2" },
    { primary: 1 },
    null,
    undefined,
  ]);
const field = (make) => (chance(3) ? { ...make() } : {});
const server = () =>
  pick([
    () => ({
      url: pick([
        "https://mcp.example/mcp",
        "http://a.example",
        "https://a.example/?k=1",
        "https://u@a.example",
        "ftp://a",
        " https://a.example ",
        "x",
        "",
        "https://a.example/ü",
        1,
      ]),
      ...field(() => ({ transport: pick(["sse", "http", "SSE ", 1]) })),
      ...field(() => ({ type: pick(["sse", "streamable-http"]) })),
      ...field(() => ({
        headers: pick([{ Authorization: "x", "X-Key": 1 }, { "a b": 1 }, {}, null, "x"]),
      })),
    }),
    () => ({
      command: pick(["npx", "uvx", "/usr/bin/x", "node", "", "a b", "~/x", ".x", 1]),
      args: pick([
        [],
        ["-y", "@a/b@1.2.3"],
        ["--token", "x"],
        ["--port", "80"],
        ["./a/b.js"],
        ["/home/x"],
        ["a=b"],
        ["~/x", "../y/"],
        ["C:/x"],
        ["x@^1.0"],
        ["@a/b/c"],
        ["//a"],
        ["-"],
        [1],
        "x",
        undefined,
        null,
      ]),
      ...field(() => ({
        env: pick([{ API_KEY: "x", B: "" }, { "A-b": 1 }, { "1a": 1 }, null, {}]),
      })),
      ...field(() => ({ cwd: pick(["", "/x", null, 1]) })),
    }),
    () => pick([null, 1, "x", [], {}, { command: "npx", url: "" }]),
  ])();
const more = () => ({
  ...field(() => ({ enabled: pick([true, false, "false", 0]) })),
  ...field(() => ({
    [pick(["toolFilter", "tools"])]: pick([
      { include: ["a"] },
      { exclude: ["a"] },
      { include: [1], exclude: [2] },
      ["a"],
      {},
    ]),
  })),
  ...(chance(8)
    ? {
        [pick(["auth", "oauth", "tls", "cert", "clientCert", "$include"])]: pick([
          true,
          false,
          null,
          "x",
        ]),
      }
    : {}),
});
const servers = () =>
  Object.fromEntries(
    several(3, () => {
      const made = server();
      const isObject = made && typeof made === "object" && !Array.isArray(made);
      return [
        pick(["files", "GitHub MCP", "a- b", "--", "é", "3", "x".repeat(130), "mcp", ""]),
        isObject ? { ...made, ...more() } : made,
      ];
    }),
  );
const provider = (key, url) => () => {
  const value = pick([
    null,
    "x",
    { [key]: secret() },
    { [key]: secret(), [url]: address() },
    { [url]: address() },
  ]);
  return value;
};
const providers = (make) => Object.fromEntries(several(3, () => [pick(PROVIDERS), make()]));

const CRONS = [
  "0 9 * * *",
  "*/5 * * * *",
  "0 9 * * 1-5",
  "0 0 30 2 *",
  "x",
  "",
  "* * * *",
  "@daily",
  "30 14 3 7 * 2030",
  "0 9 L * *",
  " 0 9 * * * ",
];
const ZONES = [
  "Europe/Berlin",
  "UTC",
  "+02:00",
  "Nowhere/None",
  "",
  "europe/berlin",
  "Asia/Tokyo",
  " UTC ",
];
const SCHEDULES = [
  () => ({ kind: "cron", expr: pick(CRONS), tz: pick(ZONES) }),
  () => ({ kind: "cron", expr: "0 9 * * *" }),
  () => ({ kind: "every", everyMs: pick([300_000, 3_600_000, 86_400_000, 90_000, 0, "1"]) }),
  () => ({ kind: "interval", minutes: pick([5, 7, 60, 120, 1440, 0, -5, 1.5, 300, 2880]) }),
  () => pick([undefined, null, "x", { kind: "at" }]),
];
const TASKS = [
  () => ({
    payload: {
      kind: pick(["agentTurn", "agentTurn", "x"]),
      message: pick([words(), "__openclaw x", "Do it"]),
      ...field(() => ({ toolsAllow: pick([["a"], ["*"], [], ["a", "*"]]) })),
      ...field(() => ({ model: word() })),
    },
  }),
  () => ({
    prompt: pick([words(), "Do it"]),
    ...field(() => ({ skills: pick([["a"], []]), skill: pick(["", "a"]) })),
    ...field(() => ({ workdir: "/x", timezone: pick(ZONES) })),
    ...(chance(6) ? pick([{ script: "x" }, { no_agent: true }]) : {}),
  }),
];
const job = () => ({
  ...pick(TASKS)(),
  schedule: pick(SCHEDULES)(),
  ...field(() => ({ id: pick(["j1", "", 4, "j 2"]) })),
  ...field(() => ({ name: pick([words(), "Daily", KEY]) })),
  ...field(() => ({ displayName: "Shown" })),
  ...(chance(6) ? { agentId: pick(["main", "dev", ""]) } : {}),
  ...(chance(9) ? { declarationKey: pick(["x", ""]) } : {}),
});
const jobs = () =>
  JSON.stringify(pick([{ jobs: several(4, job) }, { jobs: [null, job()] }, { jobs: 1 }, []]));

/** A value as JSON5 or YAML, with what each of them may hold besides. */
const json = (value) =>
  pick([
    () => JSON.stringify(value),
    () => JSON.stringify(value, null, 2).replace(/"(\w+)":/g, "$1:"),
    () => `// x\n${JSON.stringify(value).replaceAll("}", ",}").replaceAll("{,", "{")} /* y */`,
    () => JSON.stringify(value).slice(1),
    () => `{"__proto__": 1, ${JSON.stringify(value).slice(1)}`,
  ])();
const yaml = (value) =>
  pick([
    () => JSON.stringify(value),
    () => JSON.stringify(value, null, 2),
    () =>
      `# x\n${Object.entries(value)
        .map(([key, one]) => `${key}: ${JSON.stringify(one)}`)
        .join("\n")}`,
    () => `- ${JSON.stringify(value)}`,
  ])();

const environment = () =>
  lines(() => {
    const value = pick([
      word(),
      `"${word()}" # x`,
      `'${word()}'`,
      "",
      '"a\\" b"',
      "v # x",
      "v#x",
      refer("OTHER"),
    ]);
    return `${pick(["", "", "export ", " ", "# "])}${pick(NAMES)}${pick(["=", " = ", "=", " "])}${value}`;
  });
const auth = () => {
  const entry = () => ({
    auth_type: pick(["api_key", "api_key", "oauth"]),
    source: pick(["manual", "manual", "login"]),
    access_token: secret(),
  });
  return json({ credential_pool: providers(() => pick([several(3, entry), entry(), null])) });
};
const variables = () =>
  Object.fromEntries(
    several(4, () => [pick(NAMES), pick(["key", refer("OTHER"), 1, ADDRESSES[3]])]),
  );

/** Files below the folder that was chosen, if one was. */
const inFolder = (roots, files) => {
  const root = pick(roots);
  return [...new Map(files.map(([path, content]) => [root ? `${root}/${path}` : path, content]))];
};
const home = (roots, files) => {
  const all = [...files, ...skillFiles()];
  if (all.length === 0) all.push(["AGENTS.md", body(3)]);
  return { files: inFolder(roots, all), siblings: siblings(all) };
};
const LABELS = ["Name", "name", "Vibe", "Creature", "Theme", "Emoji", "Avatar"];
const identity = () =>
  lines(() => {
    const marks = pick(["**", "", "__", "*"]);
    const mark = pick(["**", "", "__", "*", "`"]);
    const start = pick(["- ", "-", "", "  - "]);
    const value = pick([
      words(),
      "_(pick something you like)_",
      "(x)",
      "**Pebble**",
      "`` a ``",
      "not set yet",
      "***",
      "_",
    ]);
    return pick([
      () => `${start}${mark}${pick(LABELS)}${pick([":", ":**", " :"])} ${value}`,
      () => `- ${marks}${pick(["Name", "Vibe", "Emoji"])}:${marks} ${value}`,
    ])();
  });
const agents = () =>
  `${body(4)}\n${pick(["", "## First Run\n", "### 🫀 Heartbeats - x\n", "# Session startup", "## Heartbeated"])}\n${body(3)}`;
const openclaw = () => {
  const inside = [
    ["AGENTS.md", agents],
    ["SOUL.md", () => body(4)],
    ["IDENTITY.md", identity],
    ["USER.md", () => body(3)],
    ["MEMORY.md", () => body(3)],
    ["TOOLS.md", () => ""],
    ["HEARTBEAT.md", () => "x"],
    ["memory/2026-01-02.md", () => body(3)],
    ["memory/2025-12-31.md", () => words()],
    ["memory/a/b.md", () => "x"],
    ["sessions/a.md", () => "x"],
    ["README.md", () => "x"],
  ]
    .filter(() => chance(2))
    .map(([path, make]) => [path, make()]);
  const entry = () =>
    pick([
      {
        model: model(),
        ...field(() => ({ id: "dev" })),
        ...field(() => ({ workspace: pick(["~/x/workspace-dev/", "C:\\a\\workspace", "/", 1]) })),
      },
      null,
    ]);
  const config = {
    agents: pick([
      undefined,
      { defaults: { model: model() } },
      {
        defaults: { model: model() },
        entries: { dev: entry(), main: entry() },
        list: several(2, entry),
      },
    ]),
    mcp: pick([undefined, null, { servers: servers() }, { servers: servers() }]),
    models: { providers: providers(provider("apiKey", "baseUrl")) },
    env: pick([undefined, { ...variables(), vars: variables() }, { vars: 1 }]),
  };
  const settings = [
    ["openclaw.json", () => json(config)],
    ["cron/jobs.json", jobs],
    [".env", environment],
  ]
    .filter(() => chance(2))
    .map(([path, make]) => [path, make()]);
  const folder = pick(["", "", "workspace", "workspace-dev"]);
  const files = inside.map(([path, content]) => [folder ? `${folder}/${path}` : path, content]);
  if (folder && chance(4)) files.push(["workspace-other/SOUL.md", "x"]);
  return home(["", ".openclaw", "workspace-dev"], [...files, ...settings]);
};
const hermes = () => {
  const inside = [
    ["SOUL.md", () => body(4)],
    ["AGENTS.md", agents],
    ["HERMES.md", () => body(3)],
    ["memories/MEMORY.md", () => lines(() => pick(["§", " § ", words(), "", words()]))],
    ["memories/USER.md", () => body(3)],
    ["skills/.bundled_manifest", () => lines(() => pick(["deploy:1", "Tools", "a", " :x"]))],
    ["logs/a.md", () => "x"],
    ["cron/jobs.json", jobs],
    [".env", environment],
    ["auth.json", auth],
    [
      "config.yaml",
      () =>
        yaml({
          model: pick([
            null,
            {
              provider: pick(PROVIDERS),
              default: pick(["gpt-5.2", "", 1]),
              model: "x",
              api_key: secret(),
              base_url: address(),
            },
          ]),
          timezone: pick([...ZONES, 1]),
          providers: providers(provider("api_key", "base_url")),
          custom_providers: several(2, () =>
            pick([null, { name: pick([...PROVIDERS, 1]), api_key: secret(), base_url: address() }]),
          ),
          mcp_servers: pick([servers(), servers(), null, []]),
        }),
    ],
  ]
    .filter(() => chance(2))
    .map(([path, make]) => [path, make()]);
  return home(["", ".hermes", "x"], inside);
};

const said = () => pick([words(), words(), body(3), "", 7, null, true, KEY]);
const bot = (id) => ({
  ...(id ? { export_id: id } : {}),
  name: pick(["Pebble", "Pebble", "pebble", words(), "x".repeat(100)]),
  ...field(() => ({ title: said() })),
  ...field(() => ({ description: said() })),
  ...field(() => ({ [pick(["instructions", "soul", "systemPrompt"])]: said() })),
  ...field(() => ({
    memories: several(4, () => pick([said(), { text: said(), content: said() }])),
  })),
  ...field(() => ({ [pick(["user_facts", "userFacts"])]: several(3, said) })),
  ...field(() => ({
    skills: several(4, () =>
      pick([
        word(),
        { name: words(), description: said(), instructions: pick([skill(), body(4), ""]) },
        {
          title: word(),
          summary: said(),
          [pick(["body", "content", "text"])]: pick([skill(), body(3)]),
        },
        null,
      ]),
    ),
  })),
  ...field(() => ({
    routines: several(4, () =>
      pick([
        {
          name: said(),
          [pick(["instruction", "prompt", "task"])]: said(),
          trigger: pick([
            "",
            "schedule",
            "Cron",
            "webhook",
            "Linear",
            "github",
            "email",
            "Slack",
            "telegram",
            "LINQ",
            "discord",
            "x",
            undefined,
          ]),
          [pick(["schedule_cron", "cron", "schedule_text", "when"])]: pick(CRONS),
          ...field(() => ({ timezone: pick(ZONES) })),
          ...field(() => ({ skills: several(3, word), details: said() })),
        },
        "x",
      ]),
    ),
  })),
  ...field(() => ({
    [pick(["apps", "plugins", "integrations"])]: several(4, () =>
      pick([
        word(),
        { name: pick([words(), "GitHub"]) },
        {
          [pick(["name", "label", "slug"])]: pick(["GitHub", words()]),
          [pick(["mcp_url", "mcpUrl"])]: pick([
            "https://a.example/mcp",
            "http://a.example",
            "https://a.example/a1B2c3D4e5a1B2c3D4e5a1B2c3D4e5",
            "https://a.example/%zz",
            "https://a.example/a%2Fb",
            "https://a.example/?",
            "x",
            `https://a.example/${KEY}`,
          ]),
          ...field(() => ({ transport: pick(["sse", "http", "stdio", "streamable-http"]) })),
          ...field(() => ({
            headers: pick([{ Authorization: "" }, { [KEY]: "" }, { "a b": "" }, []]),
          })),
        },
      ]),
    ),
  })),
  ...field(() => ({
    [pick(["workspace_files", "workspaceFiles", "files"])]: several(5, () => ({
      path: pick([
        "a.md",
        "A.md",
        "a/b.txt",
        "../x",
        "/x",
        ".env",
        "a/.git/x",
        "keys/id_rsa",
        "x.pem",
        "secrets.yaml",
        "a\\b",
        "C:x",
        " a.md ",
        "token.json",
        "auth-profiles.json",
        "a//b",
        "é.txt",
        "",
      ]),
      content: pick([words(), KEY, "a\u0000b", "é".repeat(60_000), 1, undefined]),
      ...(chance(8) ? { archive_path: "x" } : {}),
    })),
  })),
});
const grok = () => {
  const id = pick([undefined, "b1"]);
  const bots = pick([[bot(id)], [bot(id)], [bot("b1"), bot("b1")], several(3, () => bot("b1"))]);
  const whole = {
    ...pick([{ format: "grok-bot-export" }, { format: "grok-bot-export" }, {}]),
    ...pick([{ version: 1 }, { version: 1 }, { version: "1" }, {}]),
    bots,
  };
  return { files: [["grok-bot-export.json", JSON.stringify(whole)]] };
};

const rakazo = () => {
  const exported = {
    version: pick([1, 1, 1, 2]),
    bot: {
      name: pick(["Pebble", words(), "x".repeat(100)]),
      description: words(),
      instructions: pick([body(4), "", " \n"]),
      ...field(() => ({ color: pick(["#aabbcc", "x", 1]) })),
      ...field(() => ({ avatarSet: pick(["organic", "robot", "x"]) })),
    },
    memory: several(5, () => ({
      path: pick([
        "MEMORY.md",
        "MEMORY.md",
        "a/b.md",
        "../a.md",
        "x.txt",
        "/a.md",
        "C:a.md",
        "a\\b.md",
        "a.MD",
      ]),
      content: pick(["# Pebble\n\n", "# \n\n", "# a\nb\n\n", "", words(), KEY]),
    })),
    routines: several(5, () => ({
      name: pick([words(), KEY, "", "y".repeat(100)]),
      prompt: pick([words(), body(3), " "]),
      crons: several(3, () => pick(["0 9 * * *", "0 9 * * *", ...CRONS])),
      timezone: pick(ZONES),
    })),
    leftOut: pick([[], ["files"], ["files", "history"], ["x"]]),
  };
  return { files: [["rakazo-bot-export.json", JSON.stringify(exported)]] };
};

export const KINDS = { document, openclaw, hermes, grok, rakazo };
