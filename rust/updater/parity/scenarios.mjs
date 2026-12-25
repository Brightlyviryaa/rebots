// What `compare.mjs` runs against both updaters. `rules` are what the stand-in `git` and `docker`
// answer: a pattern of the command line, then the answers in turn.
export const TOKEN = "fixture-token-fixture-token-fixture-1";
const OFFICIAL = "https://github.com/elie222/rakazo";
const FORK = "https://github.com/someone/rakazo";
const APP = "ghcr.io/elie222/rakazo/app";
const COMPUTER = "ghcr.io/elie222/rakazo/computer";
const [ONE, TWO, THREE] = ["1", "2", "3"].map((digit) => digit.repeat(40));
const id = (digit) => `sha256:${digit.repeat(64)}`;
const cached = (digit) => `cached-5b8a4b51850fffd6-${digit.repeat(64)}`;
const failed = (err, code = 1) => ({ err, code });

const RELEASES = [
  `${ONE}\trefs/tags/v1.0.0`,
  `${"a".repeat(40)}\trefs/tags/v1.1.0`,
  `${TWO}\trefs/tags/v1.1.0^{}`,
  `${THREE}\trefs/tags/v1.2.0-rc.1`,
  `${THREE}\trefs/tags/v0.10.0`,
  "junk refs/tags/v9.0.0",
  `${THREE}\trefs/tags/`,
  `${THREE}\trefs/heads/v8.0.0`,
  "",
].join("\n");

const checkout = [
  ["^git rev-parse HEAD", `${ONE}\n`],
  ["^git rev-parse --abbrev-ref", "main\n"],
  ["^git remote get-url", `${OFFICIAL}.git\n`],
];
const forked = [
  ["^git rev-parse HEAD", `${ONE}\n`, `${TWO}\n`],
  ["^git remote get-url", `${FORK}.git\n`],
  ["^git ls-remote --heads", `${THREE}\trefs/heads/feature/main\n${TWO}\trefs/heads/main\n`],
];
const base = [
  ...checkout,
  ["^git ls-remote --tags", RELEASES],
  ["^git ls-remote --heads", `${TWO}\trefs/heads/main\n`],
  ["^docker buildx", `${TWO}\n${TWO}\n\n`],
  ["^docker run --rm", "20250101_a,20250202_b"],
  ["^docker ps -a --format", "rakazo-prod\t\n\ttrue\n"],
  ["^docker compose .* pull", { out: "pulled\n", err: "progress\n" }],
];

const pins = (current, previous, more = "") =>
  `# my settings\nRAKAZO_IMAGE_TAG=${current}\nRAKAZO_IMAGE_TAG_PREVIOUS=${previous}\nPOSTGRES_APP_PASSWORD=kept\n${more}`;
const post = (path, body) => ({ method: "POST", path, body });
const stable = { repoUrl: OFFICIAL, branch: "main" };
const main = { ...stable, channel: "main" };
const fork = { repoUrl: FORK, branch: "main" };
const apply = (body) => [post("/apply", body), { path: "/state" }];
/** One update from version 1.0.0, with a git checkout. */
const update = (name, body, rules, more = {}) => ({
  name,
  git: true,
  env: pins(`sha-${ONE}`, "v0.9.0"),
  rules: [...rules, ...base],
  steps: apply(body),
  ...more,
});

const WITH_COMPUTER = { RAKAZO_UPDATE_SERVICES: "supervisor, computer,,api" };
const computerPins = pins(
  `sha-${ONE}`,
  "v0.9.0",
  `RAKAZO_COMPUTER_IMAGE_TAG=sha-${ONE}\nRAKAZO_COMPUTER_IMAGE_TAG_PREVIOUS=${cached("9")}\n`,
);
const supervisor = (tag) => [
  ["^docker ps --filter .*service=supervisor", "bbbbbbbbbbbb\n"],
  ["^docker exec .*COMPUTER_IMAGE", `${COMPUTER}:${tag}\n`],
];
const computers = [...supervisor(`sha-${ONE}`), ["^docker image inspect .*Id", `${id("5")}\n`]];
const computer = (name, body, rules, more = {}) =>
  update(name, body, [...rules, ...computers], {
    settings: WITH_COMPUTER,
    env: computerPins,
    ...more,
  });

/** One scheduled update of services that run release 1.0.0. */
const running = [
  ["^docker ps --filter .*service=api", "aaaaaaaaaaaa\n"],
  ["^docker ps --filter .*service=worker", "cccccccccccc\n"],
  ["^docker ps --filter .*service=web", "dddddddddddd\neeeeeeeeeeee\n"],
  ["^docker exec .*GIT_SHA", `${ONE}\n`],
  ["^docker inspect", `${id("7")}\n`],
  ["^docker image inspect .*app", `${id("7")}\n`],
];
const scheduled = (name, rules, more = {}) => ({
  name: `scheduled: ${name}`,
  scheduled: true,
  git: true,
  env: pins("v1.0.0", "v0.9.0"),
  rules: [...rules, ...running, ...base],
  ...more,
});
const scheduledComputer = (name, rules, more = {}) =>
  scheduled(name, [...rules, ...computers], {
    settings: WITH_COMPUTER,
    env: computerPins,
    ...more,
  });

const tags = (...names) => names.join("\n");
const releaseImages = [
  [
    "^docker image ls .*app",
    tags(`sha-${ONE}`, `sha-${TWO}`, `sha-${THREE}`, `sha-${"4".repeat(40)}`, "edge", "local"),
  ],
  [
    "^docker image ls .*computer",
    tags(cached("5"), cached("6"), cached("6"), cached("8"), "cached-x", `sha-${THREE}`, "latest"),
  ],
  [`^docker image inspect ${APP}:sha-3.*RepoTags`, `["${APP}:sha-${THREE}"]\n`],
  [
    `^docker image inspect ${APP}:sha-4.*RepoTags`,
    `["${APP}:sha-${"4".repeat(40)}","${APP}:sha-${"5".repeat(40)}"]\n`,
  ],
  [`^docker image inspect ${COMPUTER}:sha-3.*RepoTags`, `["${COMPUTER}:sha-${THREE}","mine:1"]\n`],
];

const settingsOf = (name, settings, rest = {}) => ({
  name: `settings: ${name}`,
  settings,
  steps: [{ path: "/health" }, { path: "/state" }],
  ...rest,
});
const refusedSettings = (name, settings) => ({
  name: `refused settings: ${name}`,
  settings,
  noStart: true,
});

export const scenarios = [
  {
    name: "routes",
    steps: [
      { path: "/health", token: null },
      { path: "/health", method: "HEAD", token: null },
      { path: "/health", method: "POST", token: null },
      { path: "/health/", token: null },
      { path: "/state", token: null },
      { path: "/state", token: "wrong" },
      { path: "/nothing", token: null },
      { path: "/nothing" },
      { path: "/state/" },
      { path: "/state" },
      { path: "/state", method: "HEAD" },
      { path: "/state", method: "DELETE" },
      { path: "/apply" },
      post("/apply", "not json"),
      post("/apply", "null"),
      post("/apply", "[]"),
      post("/apply?async=1", {}),
      post("/plan", ""),
      post("/plan", { repoUrl: 1 }),
      post("/plan", { repoUrl: OFFICIAL }),
      post("/plan", { ...stable, channel: null }),
      post("/plan", { ...stable, channel: "beta" }),
      post("/rollback"),
    ],
  },
  {
    name: "addresses and branches",
    steps: [
      ...[
        "",
        " ",
        "x".repeat(401),
        "https://a.b/c d/e",
        "--upload-pack=x",
        "git@github.com:one",
        "git@github.com:one/../two",
        "git@github.com:/someone//rakazo.git/",
        "/local/path",
        "file:///a/b",
        "http://a.b/c/d",
        "ext::sh -c x",
        "https:///a/b",
        "https://user@a.b/c/d",
        "https://user:pw@a.b/c/d",
        "ssh://git:pw@a.b/c/d",
        "ssh://git@a.b:2222/c/d.git",
        "ssh://g%20t@a.b/c/d",
        "https://a.b/c/d?x=1",
        "https://a.b/c/d#x",
        "https://a.b/c/d?",
        "https://A.B:443/c/d/",
        "https://a.b:8443/c/d",
        "https://a.b/c",
        "https://a.b/c/%2e%2e/d",
        "https://a.b/c/é",
        "https://bücher.example/c/d",
        "HTTPS://GitHub.com/Elie222/Rakazo.GIT",
        "git@github.com:rakazobot/rakazo.git",
      ].map((repoUrl) => post("/plan", { repoUrl, branch: "main" })),
      ...[
        "",
        "-x",
        "a..b",
        "a@{b",
        "@",
        "a.",
        "/a",
        "a/",
        "a//b",
        ".a",
        "a/.b",
        "a.lock",
        "a.lock/b",
        "a b",
        "a~1",
        "a^",
        "a:b",
        "a?",
        "a*",
        "a[",
        "a\\b",
        "a\u00a0b",
        "a\u0007",
        "é".repeat(201),
        "fix/thing",
        " main ",
      ].map((branch) => post("/plan", { repoUrl: FORK, branch })),
    ],
    rules: [["^git ls-remote --heads", ""], ...base],
  },
  settingsOf("defaults", {}),
  settingsOf("own", {
    RAKAZO_IMAGE: "registry.example:5000/team/app",
    RAKAZO_COMPOSE_FILE: "a.yml; b/c.yml;./infra//b.yml",
    COMPOSE_PATH_SEPARATOR: ";",
    COMPOSE_PROJECT_NAME: " mine_1 ",
    RAKAZO_UPDATE_SERVICES: "bot, api , bot",
    RAKAZO_AUTO_UPDATE_INTERVAL_HOURS: "24",
  }),
  settingsOf("scheduled", { RAKAZO_AUTO_UPDATE_INTERVAL_HOURS: " 168 " }),
  settingsOf("a mirrored computer", {
    ...WITH_COMPUTER,
    RAKAZO_COMPUTER_IMAGE: "mirror.example/computer",
    RAKAZO_AUTO_UPDATE_INTERVAL_HOURS: "1",
  }),
  refusedSettings("folder", { RAKAZO_DEPLOY_DIR: "relative" }),
  refusedSettings("image", { RAKAZO_IMAGE: "Not/An-Image" }),
  refusedSettings("image port", { RAKAZO_IMAGE: "a.b:123456/x" }),
  refusedSettings("outside file", { RAKAZO_COMPOSE_FILE: "a.yml:../b.yml" }),
  refusedSettings("absolute file", { RAKAZO_COMPOSE_FILE: "/a.yml" }),
  refusedSettings("no file", { RAKAZO_COMPOSE_FILE: ":" }),
  refusedSettings("service", { RAKAZO_UPDATE_SERVICES: "--all" }),
  refusedSettings("itself", { RAKAZO_UPDATE_SERVICES: "updater" }),
  refusedSettings("port", { RAKAZO_UPDATER_PORT: "0" }),
  refusedSettings("hours", { RAKAZO_AUTO_UPDATE_INTERVAL_HOURS: "1.5" }),
  refusedSettings("project", { COMPOSE_PROJECT_NAME: "-p" }),
  refusedSettings("no token", { RAKAZO_UPDATER_TOKEN: "" }),
  refusedSettings("short token", { RAKAZO_UPDATER_TOKEN: "short" }),
  refusedSettings("shared token", { BETTER_AUTH_SECRET: TOKEN }),

  ...[
    ["none", null],
    ["empty", ""],
    ["quoted", `export RAKAZO_IMAGE_TAG="v1" # x\nRAKAZO_IMAGE_TAG_PREVIOUS='v0'#y\n`],
    [
      "comments",
      "RAKAZO_IMAGE_TAG= # none\n#RAKAZO_IMAGE_TAG=no\n RAKAZO_IMAGE_TAG_PREVIOUS = a#b\n",
    ],
    ["unusable", 'RAKAZO_IMAGE_TAG=$X\nRAKAZO_IMAGE_TAG_PREVIOUS="a\\"b"\n=x\nRAKAZO_IMAGE_TAG\n'],
    ["windows", "RAKAZO_IMAGE_TAG=v1\r\nRAKAZO_IMAGE_TAG=v2\r\nRAKAZO_IMAGE_TAG_PREVIOUS=v3 \r\n"],
  ].map(([name, env]) => ({ name: `env file: ${name}`, env, steps: [{ path: "/state" }] })),

  ...[
    ["windows line ends", " M a.txt\nR  b -> c\n", "a.txt\n", "", ""],
    ["only line ends", " M a.txt\n", "", "", ""],
    ["staged and new", "M  a.txt\n M b\n", "b\n", "a.txt\nb\n", "new.txt\n b \n"],
    ["unreadable difference", " M a.txt\n?? \n", failed("x"), "z\n", "new\n"],
    ["unreadable status", failed("x", 128), "", "", "new\n"],
    ["unreadable new files", "", "", "", failed("x")],
  ].map(([name, status, worktree, index, untracked]) => ({
    name: `checkout: ${name}`,
    git: true,
    rules: [
      ["^git .* status", status],
      ["^git .* diff --cached", index],
      ["^git .* diff", worktree],
      ["^git .* ls-files", untracked],
      ...base,
    ],
    steps: [{ path: "/state" }, post("/apply", fork)],
  })),
  {
    name: "checkout: git fails",
    git: true,
    rules: [["^git", failed("fatal: detected dubious ownership\n", 128)]],
    steps: [{ path: "/state" }, post("/plan", stable), post("/plan", fork), post("/apply", fork)],
  },

  {
    name: "plans",
    git: true,
    env: pins(`sha-${ONE}`, "v0.9.0"),
    rules: base,
    steps: [stable, main, { ...main, branch: "next" }, fork].map((body) => post("/plan", body)),
  },
  {
    name: "plans that need nothing",
    git: true,
    env: pins(`sha-${TWO}`, "v0.9.0"),
    rules: [["^git ls-remote --heads", `${TWO}\trefs/heads/main`], ...base],
    steps: [stable, main].flatMap((body) => [post("/plan", body), post("/apply", body)]),
  },
  {
    name: "a fork that needs nothing",
    git: true,
    env: pins(`local-${ONE}`, "v0.9.0"),
    rules: [["^git ls-remote --heads", `  ${ONE}\trefs/heads/main`], ...base],
    steps: [post("/plan", fork), post("/apply", fork), { path: "/state" }],
  },
  ...[
    ["no releases", ["^git ls-remote --tags", `${ONE}\trefs/tags/v1.0.0-rc\n`]],
    ["unreachable", ["^git ls-remote", failed("fatal: could not read\n", 128)]],
    ["no edge", ["^docker buildx", failed("not found\n")]],
    ["mixed edge", ["^docker buildx", `${ONE}\n${TWO}\n`]],
    ["unlabelled edge", ["^docker buildx", "missing\nmissing\n"]],
    ["upper case edge", ["^docker buildx", `${"AB".repeat(20)}\n`]],
    ["upper case branch", ["^git ls-remote --heads", `${"AB".repeat(20)}\trefs/heads/main\n`]],
  ].map(([name, rule]) => ({
    name: `plans: ${name}`,
    git: true,
    rules: [rule, ...base],
    steps: [stable, main, fork].map((body) => post("/plan", body)),
  })),
  {
    name: "two plans at once",
    rules: [["^git ls-remote --tags", { out: RELEASES, wait: 1500 }]],
    steps: [post("/plan", stable), { after: 400, ...post("/plan", stable) }],
    together: true,
  },

  update("stable", stable, []),
  update("stable without a checkout", stable, [], { git: false }),
  update("main", main, []),
  update("another branch", { ...main, branch: "next" }, [
    ["^git ls-remote --heads", `${THREE}\trefs/heads/next\n`],
  ]),
  update("stable and old images", stable, releaseImages),
  update("stable with another deployment", stable, [
    ["^docker ps -a --format", "rakazo-prod\t\nother\t\n"],
    ...releaseImages,
  ]),
  update("stable and unknown owners", stable, [["^docker ps -a --format", failed("x")]]),
  update("stable and unlisted images", stable, [["^docker image ls", failed("x")]]),
  update("stable and used images", stable, [
    ["^docker ps -a --filter", "aaaaaaaaaaaa\n"],
    ...releaseImages,
  ]),
  update("stable and unreadable names", stable, [
    ["^docker image inspect .*RepoTags", "not json"],
    ...releaseImages,
  ]),
  update("stable and stuck images", stable, [
    ["^docker image rm", failed("busy")],
    ...releaseImages,
  ]),
  ...["image inspect .*RepoTags", "ps -a --filter"].map((command) =>
    update(`stable and failed ${command}`, stable, [
      [`^docker ${command}`, failed("x")],
      ...releaseImages,
    ]),
  ),
  update("own environment", stable, [], {
    env: 'A="line\nRAKAZO_IMAGE_TAG=fake\n"\r\nexport RAKAZO_IMAGE_TAG = old # note\r\nB=1\r\n\r\n\r\n',
  }),
  update("yaml style environment", stable, [], { env: "\uFEFFRAKAZO_IMAGE_TAG: old\nC='x\ny'" }),
  update("no migrations", stable, [["^docker run --rm", failed("no image")]]),
  update("odd migrations", stable, [["^docker run --rm", "a,,b"]]),
  update("failed pull", stable, [["^docker compose .* pull", failed("denied\n")]]),
  update("unpublished pull", main, [
    [
      "^docker compose .* pull",
      failed('failed to resolve reference "ghcr.io/x:1": ghcr.io/x:1: not found\n'),
    ],
  ]),
  update("unpublished stable pull", stable, [
    ["^docker compose .* pull", failed("Manifest Unknown")],
  ]),
  update("failed pull and lost environment", stable, [
    ["^docker compose .* pull", { ...failed("denied"), remove: ".env" }],
  ]),
  update("failed recreate", stable, [["^docker compose .* up", failed("unhealthy\n"), "ok"]]),
  update("failed recreate and recovery", stable, [
    ["^docker compose .* up", failed("unhealthy\n", 17)],
  ]),
  update("failed recreate and lost environment", stable, [
    ["^docker compose .* up", { ...failed("unhealthy"), remove: ".env" }, "ok"],
  ]),
  update("much output", stable, [
    [
      "^docker compose .* up",
      { out: "é".repeat(9000), err: "end  \n", code: 1 },
      "x".repeat(20_000),
    ],
  ]),
  update("unwritable environment", stable, [["^docker run", ""]], {
    env: pins("$x", "y"),
    link: true,
  }),

  update("fork", fork, forked),
  update("fork from the official one", fork, [forked[0], forked[2]]),
  update("fork on another branch", { ...fork, branch: "feature/main" }, [
    ["^git rev-parse --abbrev-ref", "HEAD\n"],
    ["^git merge", failed("diverged\n", 128)],
    ...forked,
  ]),
  ...["fetch", "checkout main", "merge", "remote set-url"].map((command) =>
    update(`fork and failed ${command}`, fork, [
      [`^git ${command}`, failed("fatal: no\n", 128)],
      forked[0],
      forked[2],
    ]),
  ),
  update("fork and unknown commit", fork, [["^git rev-parse HEAD", `${ONE}\n`, "what"], ...forked]),
  update("fork and failed build", fork, [
    ["^docker compose .* up", failed("no space\n"), "ok"],
    forked[0],
    forked[2],
  ]),
  update("fork and failed restore", fork, [
    ["^docker compose .* up", failed("no space\n")],
    ["^git checkout -B", failed("no\n")],
    ...forked,
  ]),
  update("fork without a remote", fork, [["^git remote", failed("no\n")], ...forked]),
  update("fork without a commit", fork, [["^git rev-parse HEAD", "x\n"], ...forked]),
  update("fork without a checkout", fork, forked, { git: false }),
  update("fork without its branch", fork, [["^git ls-remote --heads", ""], ...forked]),

  computer("computer", stable, releaseImages),
  computer("computer on main", main, []),
  computer("computer that is behind", stable, [], {
    env: pins(`sha-${TWO}`, "v0.9.0", "RAKAZO_COMPUTER_IMAGE_TAG=latest\n"),
  }),
  computer("computer that is current", stable, supervisor(`sha-${TWO}`), {
    env: pins(`sha-${TWO}`, "v0.9.0"),
  }),
  computer("computer already moved", stable, supervisor(`sha-${TWO}`)),
  computer("computer not here", stable, [
    ["^docker image inspect .*computer.*Id", failed("no such image")],
    ["^docker compose .* up", failed("unhealthy")],
  ]),
  computer("computer without a supervisor", stable, [["^docker ps --filter", ""]]),
  computer("computer with odd supervisors", stable, [["^docker ps --filter", "zzz\n"]]),
  computer(
    "computer from elsewhere",
    stable,
    supervisor("x")
      .slice(0, 1)
      .concat([["^docker exec", "other:1\n"]]),
  ),
  computer("computer with a bad tag", stable, [], {
    env: pins(`sha-${ONE}`, "v0.9.0", "RAKAZO_COMPUTER_IMAGE_TAG=$x\n"),
  }),
  computer("computer that cannot be kept", stable, [["^docker image tag", failed("no")]]),
  computer("computer and failed recreate", stable, [["^docker compose .* up", failed("no"), "ok"]]),
  computer("computer with an own image", stable, [["^docker exec", "own.example/c:1\n"]], {
    env: `${computerPins}RAKAZO_COMPUTER_IMAGE=own.example/c\n`,
  }),
  computer("computer with a bad image", stable, [["^docker exec", "own.example/c:1\n"]], {
    env: `${computerPins}RAKAZO_COMPUTER_IMAGE=BAD\n`,
  }),
  computer("computer alone", stable, [], { settings: { RAKAZO_UPDATE_SERVICES: "computer" } }),
  computer("computer and old images", stable, [
    [`^docker image rm .*cached.*6666`, failed("in use")],
    ["^docker ps --filter label=com.docker.compose.service", "bbbbbbbbbbbb\nffffffffffff\n"],
    ["^docker exec ffff.*", `${COMPUTER}:${cached("8")}\n`],
    ...releaseImages,
  ]),
  computer("computer and unlisted images", stable, [["^docker image ls .*computer", failed("x")]]),
  computer("computer and an unreadable supervisor", stable, [
    ["^docker exec", `${COMPUTER}:sha-${ONE}\n`, failed("x")],
  ]),
  computer("computer and unknown supervisors", stable, [
    ["^docker ps --filter label=com.docker.compose.service", failed("x")],
    ...releaseImages,
  ]),

  ...[
    ["", pins(`sha-${TWO}`, `sha-${ONE}`), []],
    [": nothing to go back to", "RAKAZO_IMAGE_TAG=v1\n", []],
    [": the same", pins("v1", "v1"), []],
    [": failed", pins(`sha-${TWO}`, `sha-${ONE}`), [["^docker compose .* up", failed("x"), "ok"]]],
  ].map(([name, env, rules]) =>
    update(`rollback${name}`, null, rules, {
      env,
      steps: [post("/rollback"), { path: "/state" }, post("/rollback")],
    }),
  ),
  ...[
    ["", [], computerPins],
    [": no pin", [], pins(`sha-${TWO}`, `sha-${ONE}`)],
    [": not here", [["^docker image inspect .*cached", failed("x")]], computerPins],
    [
      ": mixed",
      supervisor("other").concat([
        ["^docker image inspect .*other", failed("x")],
        ["^docker compose .* up", failed("x")],
      ]),
      computerPins,
    ],
  ].map(([name, rules, env]) =>
    computer(`rollback of a computer${name}`, null, rules, {
      env,
      steps: [post("/rollback"), { path: "/state" }],
    }),
  ),

  update("not waited for", stable, [["^docker compose .* pull", { out: "slow", wait: 1200 }]], {
    steps: [
      post("/apply?async=1", stable),
      { after: 500, path: "/state" },
      post("/apply?async=1", stable),
      post("/apply", stable),
      post("/rollback"),
      { after: 2500, path: "/state" },
    ],
  }),
  update("not waited for and refused", fork, forked, {
    git: false,
    steps: [post("/apply?x=1&async=1", fork), { after: 800, path: "/state" }],
  }),
  update("left by its caller", stable, [["^docker compose .* pull", { out: "slow", wait: 1000 }]], {
    steps: [
      { ...post("/apply", stable), leave: 700 },
      { after: 2500, path: "/state" },
    ],
  }),
  update(
    "stopped while it runs",
    stable,
    [["^docker compose .* pull", { out: "slow", wait: 1500 }]],
    {
      steps: [post("/apply?async=1", stable), { after: 600, stop: true }],
    },
  ),

  scheduled("update", releaseImages),
  scheduled("nothing to do", [["^docker exec .*GIT_SHA", `${TWO}\n`]]),
  scheduled("nothing to do and pinned", [["^docker exec .*GIT_SHA", `${TWO}\n`]], {
    env: pins(`sha-${TWO}`, "v0.9.0"),
  }),
  scheduled("mixed releases", [
    ["^docker exec cccc", `${TWO}\n`],
    ["^docker compose .* up", failed("x")],
  ]),
  scheduled("mixed images", [["^docker inspect cccc", `${id("8")}\n`]]),
  scheduled("a stopped service", [
    ["^docker ps --filter .*service=worker", "\n"],
    ["^docker exec .*GIT_SHA", `${TWO}\n`],
  ]),
  scheduled("a stopped API", [["^docker ps --filter .*service=api", ""]]),
  scheduled("unlisted services", [["^docker ps --filter .*service=web", failed("x")]]),
  scheduled("an edge build", [["^docker exec cccc", `${"9".repeat(40)}\n`]]),
  scheduled("a pre-release", [
    ["^git ls-remote --tags", `${ONE}\trefs/tags/v1.0.0-rc.1\n${TWO}\trefs/tags/v1.1.0\n`],
  ]),
  scheduled("an unknown image", [["^docker inspect", "x"]]),
  scheduled("a release not kept here", [
    ["^docker image inspect .*app.*Id", failed("no"), `${id("7")}\n`],
  ]),
  scheduled("a release not published", [
    ["^docker image inspect", failed("no")],
    ["^docker pull", failed("no")],
  ]),
  scheduled("a changed image", [["^docker image inspect .*app.*Id", `${id("8")}\n`]]),
  scheduled("other image names", [], { env: `${pins("v1", "v0")}RAKAZO_IMAGE=own/app\n` }),
  scheduled("image names in the file", [], { env: `${pins("v1", "v0")}RAKAZO_IMAGE=${APP}\n` }),
  scheduled("no environment", [], { env: null }),
  scheduled("failed pull", [["^docker compose .* pull", failed("denied\n")]]),
  scheduled("failed recreate", [["^docker compose .* up", failed("unhealthy\n"), "ok"]]),
  scheduled("failed recovery", [["^docker compose .* up", failed("unhealthy\n")]]),
  scheduled("no checkout", [], { git: false }),
  scheduledComputer("computer", releaseImages),
  scheduledComputer("computer from elsewhere", [], {
    env: `${computerPins}RAKAZO_COMPUTER_IMAGE=own.example/c\n`,
  }),
  scheduledComputer("computer is current", [
    ...supervisor(`sha-${TWO}`),
    ["^docker exec .*GIT_SHA", `${TWO}\n`],
  ]),
  scheduledComputer("computer is not here", [
    ["^docker image inspect .*computer.*Id", failed("x")],
    ["^docker compose .* up", failed("x")],
  ]),
];
