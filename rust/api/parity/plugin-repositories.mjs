import { createHash } from "node:crypto";
import { choose } from "../../mcp/parity/source-descriptions.mjs";
import { VALUES } from "../../mcp/parity/wrong.mjs";

// Repositories with plugins, and lists of plugins, put together at random. A few of their parts
// are wrong.

const hash = (text) => createHash("sha1").update(text).digest("hex");
export const COMMIT = hash("commit");
const TREE = hash("tree");
const API = "https://api.github.com/repos";
const RAW = "https://raw.githubusercontent.com";
export const REGISTRIES = [
  {
    name: "Cursor",
    path: "/cursor/plugins",
    list: ".cursor-plugin/marketplace.json",
    manifest: ".cursor-plugin/plugin.json",
  },
  {
    name: "xAI",
    path: "/xai-org/plugin-marketplace",
    list: ".grok-plugin/marketplace.json",
    manifest: ".grok-plugin/plugin.json",
    index: ".grok-plugin/plugin-index.json",
  },
];
const SCHEMA = "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json";
const NAMES = ["review", "Deploy", "deploy", "write-docs", "x", "Ünder", "pages", "a b", "browser"];
const WORDS = ["Reviews code", "For Grok Bot and Grok  bot", "Écrit", "", " spaced ", "it's: odd"];
const BESIDE = [
  "scripts/run.py",
  "scripts/deep/er.sh",
  "references/a.md",
  "references/B.md",
  "data.json",
  "assets/logo.png",
  "notes.txt",
  "LICENSE",
  "Makefile",
  ".hidden",
  "é.md",
  "a b.md",
  "SKILL.md.bak",
];
const MANIFESTS = [
  "plugin.json",
  ".cursor-plugin/plugin.json",
  ".grok-plugin/plugin.json",
  ".claude-plugin/plugin.json",
  ".codex-plugin/plugin.json",
  ".other-plugin/plugin.json",
];
/** One in so many parts is wrong. */
const RARELY = 40;
const FAILURES = [
  "Request failed: HTTP 404",
  "Request failed: HTTP 403",
  "Request failed: HTTP 500",
  "fetch failed",
];

function makers(pick) {
  const { one, some, list } = choose(pick);
  const seldom = (usual, others) => (pick(RARELY) ? usual : one(...others));
  const words = () => one(...WORDS);
  const said = () => {
    const file = one(...BESIDE);
    return one(
      `See [it](${file}).`,
      `See [it](./${file} "why").`,
      `Run \`python ${file}\` now`,
      `Run \`./${file}\``,
      `${file} and ${one(...BESIDE)}`,
      `<${file}>`,
      `\`\`\`sh\nbash ${file} --x\n\`\`\``,
      `/${file}`,
      `../${file}`,
      `see ${file.toUpperCase()}.`,
      `https://x.test/${file}`,
      "Do $ARGUMENTS well.",
      "# A heading",
      "",
    );
  };
  const skill = () => {
    const body = list(4, said).join(one("\n", "\n\n", "\r\n"));
    const name = seldom(one(...NAMES), ["", "x".repeat(70), "a/b", '"quoted"', "[1]", "null"]);
    const more = one("", "", "license: MIT\n", "allowed-tools: [a, b]\n", "x: {\n");
    return seldom(`---\nname: ${name}\ndescription: ${words()}\n${more}---\n${body}`, [
      body,
      `---\nname: ${name}\n---\n${body}`,
      `---\r\nname: ${name}\r\ndescription: x\r\n---\r\n${body}`,
      "",
      `\ufeff---\nname: ${name}\ndescription: x\n---\n${body}`,
    ]);
  };
  const server = () =>
    seldom(
      {
        url: seldom(one("https://mcp.test/a", "https://mcp.test/b", "https://x.ai/mcp"), [
          "http://mcp.test/",
          "https://u:p@mcp.test/",
          "https://mcp.test/?token=a",
          "https://mcp.cursor.com./x",
          "nothing",
          // biome-ignore lint/suspicious/noTemplateCurlyInString: a placeholder an app would fill in
          "https://${HOST}/mcp",
          ...VALUES,
        ]),
        ...some({
          type: () => seldom(one("http", "sse", "streamable-http"), ["stdio", "ws", ...VALUES]),
          headers: () =>
            seldom(
              some({
                "x-team": "a",
                Authorization: "Bearer abc",
                "x-grok-id": "1",
                "X-Team": " b ",
                "bad name": "x",
                // biome-ignore lint/suspicious/noTemplateCurlyInString: as above
                "x-key": "${KEY}",
                "x-ü": "ü",
                "x-odd": "a\nb",
                "x-far": "→",
              }),
              VALUES,
            ),
        }),
        ...(pick(12) ? {} : { auth: { client: "x" } }),
      },
      [{ command: "npx", args: ["x"] }, ...VALUES],
    );
  const servers = () => {
    const names = list(3, () => one("Linear", "linear", "b", "é", "10", "2", "$schema"));
    const held = Object.fromEntries(names.map((name) => [name, server()]));
    return seldom(JSON.stringify(pick(5) ? { mcpServers: held } : held), [
      "{",
      JSON.stringify({ mcpServers: one(...VALUES) }),
      JSON.stringify(one(...VALUES)),
    ]);
  };
  const manifest = (path) => {
    const text = (value) => () => (pick(20) ? value : one(...VALUES));
    const fields = {
      ...(path === "plugin.json" ? { $schema: seldom(SCHEMA, ["other", ...VALUES]) } : {}),
      name: seldom(one("tools", "a.b-c", "0"), ["", "A", "a--b", "a..b", "-a", ...VALUES]),
      ...some({
        version: text("1.0.0"),
        description: text(words()),
        homepage: text("https://x.test"),
        repository: text("https://github.com/a/b"),
        license: text("MIT"),
        author: () =>
          seldom({ name: "Ann" }, [{ email: "a", url: "b" }, { more: 1 }, { name: 1 }, ...VALUES]),
        keywords: () => seldom(["a", "b"], VALUES),
        extensions: () => ({}),
        hooks: () => "./hooks.json",
        2: () => 1,
        displayName: text(" Shown "),
        category: text("Design"),
        logo: () => one("./logo.svg", "a/b.PNG", "/x.png", "../x.png", "x.gif", ".png", 1),
      }),
    };
    return seldom(JSON.stringify(fields), ["{", JSON.stringify(one(...VALUES)), ""]);
  };
  return { one, seldom, some, list, words, skill, servers, manifest };
}

/** The files of a plugin with what they hold. */
function plugin(pick, make) {
  const { one, list, skill, servers, manifest } = make;
  const files = {};
  const beside = (folder) => {
    for (const file of list(4, () => one(...BESIDE))) files[`${folder}${file}`] = `text of ${file}`;
  };
  const kind = pick(5);
  if (kind > 1) {
    const path = pick(4) ? one("plugin.json", ".cursor-plugin/plugin.json") : one(...MANIFESTS);
    files[path] = manifest(path);
    if (!pick(8)) files[one(...MANIFESTS)] = manifest("");
  }
  if (kind === 1 || !pick(12)) {
    files["SKILL.md"] = skill();
    beside("");
  }
  const roots = kind > 1 && pick(8) ? ["skills/"] : ["skills/", "", "more/deep/", "a/skills/"];
  for (const name of list(4, () => one("one", "two", "Three", "two/inner", "é", "a b"))) {
    const folder = `${one(...roots)}${name}/`;
    if (pick(12)) files[`${folder}${pick(25) ? "SKILL.md" : "skill.md"}`] = skill();
    beside(folder);
  }
  for (const name of list(2, () => one("agent", "Deploy", "x.y"))) {
    if (pick(3) === 0) files[`agents/${name}.md`] = skill();
    if (pick(3) === 0) files[`commands/${one("", "_")}${name}.md`] = skill();
  }
  if (pick(2)) files[one("mcp.json", ".mcp.json")] = servers();
  if (!pick(10)) files[one("mcp.json", ".mcp.json")] = servers();
  if (!pick(6)) files[one("rules/a.mdc", "hooks/hooks.json", ".lsp.json", "automations/x")] = "x";
  return files;
}

/** What GitHub lists of these files. */
function tree(pick, { one, seldom }, files) {
  const listed = Object.entries(files).map(([path, text]) => {
    const blob = `blob ${Buffer.byteLength(text)}\0${text}`;
    const entry = {
      path,
      mode: seldom("100644", ["120000", "160000", "100755"]),
      type: seldom("blob", ["commit", "tree"]),
      size: seldom(Buffer.byteLength(text), [undefined, 0, 90_000, 400_000, 600_000]),
      sha: seldom(hash(blob), [undefined, hash("other"), "short"]),
    };
    return entry;
  });
  // GitHub sorts them, but nobody has to rely on it.
  if (!pick(4)) listed.reverse();
  if (!pick(60)) listed.push({ path: one("../x", "a//b", "a%b"), type: "blob", mode: "100644" });
  return seldom({ tree: listed, truncated: false }, [
    { tree: listed, truncated: true },
    { tree: listed },
    { tree: listed },
    { tree: listed },
    {},
  ]);
}

/** A question about one repository, with what GitHub answers. */
export function repository(pick) {
  const make = makers(pick);
  const { one, seldom } = make;
  const folder = pick(3) ? "" : one("pack", "deep/pack");
  const pin = pick(5) ? "" : `@${seldom(COMMIT, [hash("other"), "main", "v1/x"])}`;
  const source = `https://github.com/Acme/Tools${pin}${folder && `#${folder}`}`;
  const files = Object.entries(plugin(pick, make));
  const inside = pick(40) ? (folder ? `${folder}/` : "") : "other/";
  const placed = Object.fromEntries(files.map(([path, text]) => [`${inside}${path}`, text]));
  if (folder) placed["README.md"] = "x";
  const commit = { sha: seldom(COMMIT, ["short", null]), commit: { tree: { sha: TREE } } };
  const repo = "/acme/tools";
  const asked = new URLSearchParams({ per_page: "1", ...(pin ? { sha: pin.slice(1) } : {}) });
  const answers = {
    [`${API}${repo}/commits?${asked}`]: seldom(JSON.stringify([commit]), ["[]", "{}", "{"]),
    [`${API}${repo}/git/trees/${TREE}?recursive=1`]: JSON.stringify(tree(pick, make, placed)),
  };
  for (const [path, text] of Object.entries(placed)) {
    const place = path.split("/").map(encodeURIComponent).join("/");
    const given = pick(60) ? text : { failure: one(...FAILURES) };
    answers[`${RAW}${repo}/${COMMIT}/${place}`] = given;
  }
  return { source, preview: pick(2) === 0, answers };
}

/** A question about one of the lists, with what GitHub answers. */
export function registry(pick) {
  const make = makers(pick);
  const { one, seldom, some, list, words } = make;
  const at = pick(REGISTRIES.length);
  const { path, list: listed, manifest, index } = REGISTRIES[at];
  const files = {};
  const names = ["stripe", "github", "teaching", "Teaching", "origin-apps", "my_ünit-x", "a", "0"];
  const folders = ["stripe", "plugins/a", "./teaching", "b", "c d"];
  const entry = () => {
    const folder = one(...folders);
    const url = one(
      "https://github.com/Acme/a",
      "https://github.com/acme/a.git",
      "https://x.test/a/b",
    );
    const pin = one(COMMIT, COMMIT, hash("other"), "short");
    const source = one(
      folder,
      `./${folder}`,
      url,
      `${url}@${pin}#x`,
      { source: "url", url, sha: pin },
      {
        source: "url",
        url: `${url}@${COMMIT}`,
        sha: pin,
        path: one("./x", "/x", "x", "..", "", 1),
      },
      { type: "local", path: `./${folder.replace("./", "")}` },
      { type: "local", path: folder },
      ...VALUES.slice(0, 4),
    );
    return {
      name: seldom(one(...names), ["", " ", "x".repeat(121), ...VALUES]),
      source,
      ...some({
        description: () => seldom(words(), ["x".repeat(4001), ...VALUES]),
        keywords: () => seldom(["pay", "money"], [Array(51).fill("a"), ...VALUES]),
        category: () => seldom(one("Developer-Tools", "design", " Finance "), VALUES),
        homepage: () => seldom("https://x.test/a", ["x", " https://x.test ", ...VALUES]),
        domains: () => seldom(["x.test"], VALUES),
      }),
    };
  };
  const answers = {};
  const at_head = (file) => `${RAW}${path}/HEAD/${file}`;
  const plugins = list(8, entry);
  answers[at_head(listed)] = seldom(JSON.stringify({ plugins }), [
    "{",
    JSON.stringify({ plugins: one(...VALUES) }),
    JSON.stringify(one(...VALUES)),
    { failure: one(...FAILURES) },
  ]);
  for (const folder of ["stripe", "plugins/a", "teaching", "b", "c d"]) {
    const held = plugin(pick, make);
    if (pick(3)) held[manifest] = make.manifest(manifest);
    for (const [file, text] of Object.entries(held)) files[`${folder}/${file}`] = text;
  }
  for (const [file, text] of Object.entries(files)) {
    answers[at_head(file)] = pick(40) ? text : { failure: one(...FAILURES) };
  }
  if (index) {
    const part = () => some({ description: () => one("http", "http", "stdio"), name: "x" }, 2);
    const parts = () => (pick(RARELY * 4) ? list(3, part) : one(...VALUES));
    const kinds = {
      skills: parts,
      agents: parts,
      commands: parts,
      mcpServers: parts,
      hooks: parts,
    };
    const known = names.filter(() => pick(4));
    const about = known.map((name) => [
      name,
      {
        ...some({ sha: () => seldom(COMMIT, [hash("other")]) }, 2),
        components: Object.fromEntries(
          Object.entries(some(kinds, 2)).map(([kind, made]) => [kind, made]),
        ),
      },
    ]);
    answers[at_head(index)] = seldom(JSON.stringify({ plugins: Object.fromEntries(about) }), [
      "{",
      { failure: one(...FAILURES) },
    ]);
  } else {
    answers[`${API}${path}/git/trees/HEAD?recursive=1`] = JSON.stringify(tree(pick, make, files));
  }
  const query = one("", "", "", "stripe", "pay mon", "des", "ünit", "finance", "zzz", "acme-a");
  return { registry: at, query, answers };
}
