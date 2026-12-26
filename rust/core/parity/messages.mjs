// Asks TypeScript and Rust the same questions about what people write in chats: whom a message is
// for, which passage a reply quotes, what a bot is told of files, what looks like a command or a
// credential, and what is left of a service's message. Prints every difference.
//
//   cargo build -p rakazo-core --example messages
//   node --import tsx core/parity/messages.mjs target/debug [rounds] [question]
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { workspace } from "../../api/parity/workspace.mjs";

const { containsRandomToken, looksLikeCredential, parseMessagingCommand, resolveGroupTargets } =
  await workspace("@rakazo/core");
const { linkLabel } = await workspace("@rakazo/contracts");
const { deriveMessageQuote } = await workspace("@rakazo/core/message-quote");
const api = new URL("../../../apps/api/src/", import.meta.url).href;
const { buildSendPrompt } = await import(`${api}content/artifacts.ts`);
const integrations = new URL(
  "../../../packages/adapters/src/providers/integration/",
  import.meta.url,
);
const { sanitizeIntegrationError } = await import(`${integrations}composio/composio-errors.ts`);

const [built, rounds = "50000", only] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];
const some = (most, make) => Array.from({ length: below(most + 1) }, make);
const chance = (one) => below(one) === 0;

const names = [
  ...[
    "Ann",
    "ann",
    "Ann Lee",
    "Bo",
    "王",
    "王五",
    "Writer",
    "スー",
    "Émile",
    "all",
    "All",
    "所有人",
  ],
  ...[
    "everyone",
    "a.b",
    "C++",
    " Bo ",
    "",
    "İx",
    "ıx",
    "ẞa",
    "ßa",
    "ΣΑΣ",
    "x_1",
    "K9",
    "bot-7",
    "ᾳ",
  ],
  ...["😀", "😀 Fun", "멈춰", "a|b", "(x)", "ς", "ſt", "K"],
];
const around = [
  ...[
    "@",
    "@",
    "@",
    "@",
    " ",
    " ",
    " ",
    "\n",
    "\n\n",
    "\t",
    "    ",
    "`",
    "``",
    "```",
    "~~~",
    "\n```\n",
  ],
  ...[
    "[",
    "]",
    "](",
    ")",
    "(",
    "\\",
    "/",
    ".",
    "x.com/",
    "https://x.com/",
    "www.a.b",
    "a@",
    "+",
    "-",
  ],
  ...[
    "_",
    ",",
    "，",
    "你看下",
    "请",
    "x",
    "7",
    "é",
    "\u0345",
    "- ",
    "1. ",
    "* ",
    "*",
    "@all",
    "@everyone",
  ],
  ...[
    "\n    ",
    "\n\t",
    "\n \t\n",
    "\n   ```",
    "\n    ~~~",
    "\r",
    "\u2028",
    "+ ",
    "\n\n    x\n    ",
    "`@all`",
  ],
  ...["@所有人", "@ALL", "word ", "http://", "page:x", "\u3000", "ー", "<", ">", '"', "'"],
];
const line = (most = 14) => [...some(most, () => pick(chance(3) ? names : around))].join("");

const hex = (length) => Array.from({ length }, () => pick([..."abcdefXYZ0123456789_-"])).join("");
const secrets = [
  ...[
    "sk-",
    "sk-ant-",
    "sk-ant-api03-",
    "sk-proj-",
    "ghp_",
    "github_pat_",
    "xoxb-",
    "AKIA",
    "AIza",
  ],
  ...["glpat-", "hf_", "sk_live_", "rk_live_", "whsec_", "rkz_", "rkpa_", "bearer ", "Bearer\n"],
  ...["api key: ", "api_key:", 'API-KEY" : \n "', "x_apikey:", "-----BEGIN PRIVATE KEY-----"],
  ...["-----BEGIN A 1 PRIVATE KEY-----", "bearer", "api key :\r\n", "AKIAABCDEFGHIJKLMNOP"],
];
const secret = () =>
  some(4, () => pick([() => pick(secrets), () => hex(below(50)), () => pick(around)])())
    .concat(chance(2) ? [pick(secrets) + hex(20 + below(20)) + pick(["", ".", "=", ":", "!"])] : [])
    .join("");

const services = [
  ...["composio_api_key", "COMPOSIO-API-KEY", "COMPOSIO_API_KEY ", "access_token", "Access-Token"],
  ...["refreshtoken", "id_token", "session-token", "client_secret", "ApiKey", "password", "passwd"],
  ...[
    "secret",
    "xsecret",
    "secrets",
    "\u017fecret",
    "to\u212aen",
    "ak_",
    "ck_a1",
    "sk-or-v1-",
    "bearer ",
  ],
  ...[
    "Bearer\n",
    "=",
    ":",
    " = ",
    "\n:\t",
    '"',
    "'",
    '\\"',
    "\\",
    ";",
    ";a=",
    ";a_1:",
    ",",
    "&",
    "}",
  ],
  ...[" ", "\n", "\u2028", "\u00a0", "abc", "9_", "\u{1f600}", "\u00e9", "[redacted]", "$1", "$&"],
];

const stops = [
  ...["stop", "Stop now", "STOPP", "stopp jetzt", "detente", "stop nu", "przestań", "стоп", "停止"],
  ...["止めて", "arrête", "pare", "멈춰", "dur", "रुको", "עצור", "หยุด", "yes", "no", "leave", "it"],
];
const ends = ["", " ", "  ", ".", "!", "?", "…", "。", "！", "।", "¡", "¿", "\n", "\u3000", "!."];

const addresses = [
  ...["https://www.example.com/a/b", "http://example.com", "https://Example.com/", "x", ""],
  ...[
    "https://e.com/caf%C3%A9",
    "https://e.com/%E0%A4%A",
    "https://e.com/a%2Fb%23c",
    "mailto:a@b.c",
  ],
  ...["https://e.com:8080/averyveryveryverylongpaththatgoeson", "https://xn--bcher-kva.example/x"],
  ...[
    "https://e.com/%F0%9F%98%80%F0%9F%98%80%F0%9F%98%80%F0%9F%98%80%F0%9F%98%80%F0%9F%98%80%F0%9F",
  ],
  ...["https://averyveryverylonghostnamethatisfortyunits.example.com/some/long/path%E2%80%8B?q=1"],
  ...["https://e.com/a?b=c#d", "HTTPS://E.com/A", "https://bücher.example/ü", "https://e.com//"],
];
const address = () => {
  const href = pick(addresses);
  const text = pick([
    () => href,
    () => href.replace(/^https?:\/\//, ""),
    () => href.toUpperCase(),
    () => `${href}/`,
    () => {
      try {
        return decodeURI(href);
      } catch {
        return href;
      }
    },
    () => pick(addresses),
    () => ` ${href} `,
  ])();
  return { do: "label", text, href };
};

const written = [
  ...[
    "**bold**",
    "*it*",
    "`code`",
    "a",
    "b c",
    "  ",
    "\n",
    "\n\n",
    "\r\n",
    "- one\n",
    "# Head\n",
    "é",
    "é",
  ],
  ...[
    "https://www.example.com/a/b",
    "[label](https://x.com)",
    "|a|b|\n|-|-|\n|c|d|\n",
    "😀",
    "\u00a0",
  ],
  ...["e.g. ", "https://e.com/caf%C3%A9", "\t", "x_y", "> quote\n", "word ", "```\nx\n```\n", "~"],
];
const quoted = () => {
  const role = pick(["user", "bot"]);
  const text = some(10, () => pick(written)).join("");
  const from = below(text.length + 1);
  const part = text.slice(from, from + 1 + below(30));
  const hint = pick([
    () => part,
    () => part.replace(/[*`#>|]/g, ""),
    () => part.replace(/\s+/g, pick([" ", "\n", "  "])),
    () => pick(written),
    () => part.normalize(pick(["NFD", "NFC"])),
  ])();
  return { do: "quote", role, text, hint };
};

const marker = "Use these connectors if relevant:";
const asks = {
  recipients: () => {
    const members = Array.from({ length: 1 + below(4) }, () => pick(names));
    const people = some(3, () => pick(names));
    const id = (letter, list) => `${letter}${below(list.length + 1)}`;
    return {
      do: "recipients",
      text: line(),
      members,
      people,
      bots: chance(4) ? some(2, () => id("m", members)) : [],
      chosen: chance(4) ? some(2, () => id("p", people)) : [],
      ...(chance(3) ? { replied: id("m", members) } : {}),
    };
  },
  stop: () => ({
    do: "stop",
    text: pick(ends) + pick(ends) + pick(stops) + pick(ends) + pick(ends),
  }),
  credential: () => ({ do: "credential", text: secret() }),
  token: () => ({
    do: "token",
    text: some(5, () =>
      pick([
        () => pick([" ", "\n", ".", "-", "_", "+", "=", "/", "é", "a", "1", "A", ""]),
        () => some(50, () => pick([..."abcXYZ019_-"])).join(""),
        () => "aB1".repeat(8 + below(6)),
        () => "Ab3dEf6hIj9kLm2nOp5qRs8tUv1wXy4z",
      ])(),
    ).join(""),
  }),
  redact: () => ({ do: "redact", text: some(12, () => pick(services)).join("") }),
  label: address,
  prompt: () => ({
    do: "prompt",
    text: some(4, () =>
      pick([
        "a",
        " ",
        "\n",
        `${marker} A, B.`,
        `\n${marker} .`,
        `${marker} x.\u2028`,
        "$&",
        marker,
      ]),
    ).join(""),
    files: some(2, () => pick(["a", 'b"', "c\n1", "é.png", "\u2028"])),
    apps: some(3, () => pick(["A", " B ", "", "C, D", "$1"])),
  }),
  quote: quoted,
};
const kinds = only ? [asks[only]] : Object.values(asks);
const asked = Array.from({ length: Number(rounds) }, () => {
  const one = pick(kinds)();
  // Text cut inside an emoji is no question: requests never hold one.
  return JSON.parse(JSON.stringify(one, (_, value) => value?.toWellFormed?.() ?? value));
});

const answers = {
  stop: ({ text }) => parseMessagingCommand(text) === "stop",
  credential: ({ text }) => looksLikeCredential(text),
  token: ({ text }) => containsRandomToken(text),
  redact: ({ text }) => sanitizeIntegrationError(new Error(text)),
  label: ({ text, href }) => linkLabel(text, href),
  prompt: ({ text, files, apps }) => {
    const artifacts = files.map((name) => ({
      name,
      mimeType: Buffer.byteLength(name) % 2 === 0 ? "image/png" : "text/plain",
      size: 7,
    }));
    return buildSendPrompt(text, artifacts, apps);
  },
  quote: ({ role, text, hint }) => {
    const format = role === "user" ? "plain-text" : "markdown";
    const found = deriveMessageQuote([{ kind: "text", text }], hint, format);
    return found === undefined ? "missing" : { found };
  },
  recipients: ({ text, members, people, bots, chosen, replied }) => {
    const named = (letter, list) => list.map((name, at) => ({ id: `${letter}${at}`, name }));
    const found = resolveGroupTargets(
      {
        text,
        members: named("m", members),
        people: named("p", people),
        explicitMentions: bots,
        explicitPeople: chosen,
      },
      replied,
    );
    return [found.botIds, found.alertUserIds ?? null, found.namesNobody];
  },
};

const { stdout } = spawnSync(join(built, "examples/messages"), {
  input: asked.map((one) => JSON.stringify(one)).join("\n"),
  maxBuffer: 1 << 30,
});
const given = stdout.toString().trim().split("\n").map(JSON.parse);
let different = asked.length - given.length;
let formatted = 0;
let found = 0;
for (const [index, one] of asked.entries()) {
  if (given[index] === "formatted") {
    formatted += 1;
    continue;
  }
  const [node, rust] = [answers[one.do](one), given[index]].map((answer) => JSON.stringify(answer));
  if (rust?.startsWith('{"found"')) found += 1;
  if (node === rust) continue;
  different += 1;
  if (different < 10) console.log(JSON.stringify(one), "\n  node", node, "\n  rust", rust);
}
console.log(
  `${asked.length} questions, ${different} different (${found} quotes found, ${formatted} left to TypeScript)`,
);
process.exit(different ? 1 : 0);
