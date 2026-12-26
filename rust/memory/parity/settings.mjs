// Has TypeScript and Rust say what they make of the settings of memory services before anything is
// sent, and prints every difference.
//
//   cargo build -p rakazo-memory --example memory_settings
//   node --import tsx memory/parity/settings.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";

const typescript = (path) =>
  import(new URL(`../../../packages/adapters/src/memory/${path}`, import.meta.url).href);
const {
  assertMemoryProviderSettings,
  keptMemoryProviderSettings,
  memoryProviderConnectionLabel,
  memoryProviderCredentialTarget,
  memoryProviderDescriptors,
  memoryProviderRequiresPrivateEndpoint,
} = await typescript("memory-provider-factory.ts");
const { knownMemoryProvider } = await typescript("memory-providers.ts");

const [built, rounds = "50000"] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];

const PLACES = [
  ...["https://a.example", "https://A.example:443/", " https://a.example// ", "http://a.example/x"],
  ...["http://localhost:8000", "http://127.0.0.1/mcp", "https://10.0.0.4/mcp/", "https://[::1]/a"],
  ...["https://[fd00::1]", "https://169.254.169.254", "https://metadata.google.internal", "box"],
  ...[
    "https://box.local/mcp?",
    "https://me:pw@a.example",
    "https://@a.example",
    "https://a.example#",
  ],
  ...[
    "https://a.example/ü/mcp",
    "https://bücher.example",
    "ftp://a.example",
    "HTTP://LOCALHOST/MCP",
  ],
  ...[
    "https://0x7f.1",
    "https://1.1.1.1//mcp//",
    "https://a.example/mcp/%2f",
    "https://localhost.",
  ],
  ...[
    "https://api.honcho.dev",
    "https://100.64.1.1",
    "https://a.internal",
    "https://a\u0000b",
    "//x",
  ],
  ...["https://[::ffff:10.0.0.1]/", "https://[::ffff:169.254.169.254]", "https://192.0.0.8/mcp"],
];
const WORDS = ["", " ", "a", " a ", "true", "false", "1", "0", "TRUE", "é😀", "\u200b", "\ufeffa"];
const IDS = ["w", "a_b-C", "w w", "bot-1", "rakazo-shared", "rakazo-shared ", "x".repeat(513), "é"];
const BANKS = [
  "a",
  "b",
  " a ",
  "B",
  "é",
  "😀",
  "\uffee",
  "..",
  ".",
  "a b",
  "a/b",
  "RAKAZO-a",
  "rakazo",
];
const values = {
  apiKey: () => pick([...WORDS, "12345678", "x".repeat(4_097)]),
  token: () => pick(WORDS),
  mode: () => pick(["cloud", "local", "local", "local", "other", "", " cloud"]),
  baseUrl: () => pick([...PLACES, ...WORDS]),
  endpoint: () => pick([...PLACES, ...WORDS]),
  networkTrust: () => pick(["public", "private", "", "other"]),
  allowWrites: () => pick(WORDS),
  brainLabel: () => pick([...WORDS, "My brain", "x".repeat(300)]),
  workspaceId: () => pick([...IDS, ...WORDS]),
  userPeerId: () => pick([...IDS, ...WORDS]),
  reasoningLevel: () => pick(["low", "most", ""]),
  indexNotes: () => pick(WORDS),
  recallBanks: () =>
    pick([
      () => Array.from({ length: below(13) }, () => pick(BANKS)).join(pick([",", ", ", ",,"])),
      () => Array.from({ length: below(13) }, (_, at) => `b${at}`).join(),
      () => "x".repeat(pick([256, 257, 2_048, 2_049])),
      () => pick(WORDS),
    ])(),
  retainConversations: () => pick(WORDS),
  autoRecall: () => pick(WORDS),
  recallBudget: () => pick(["low", "mid", "high", "most", ""]),
  recallFacts: () => pick(WORDS),
  skipUnrelated: () => pick(WORDS),
  other: () => pick(WORDS),
};

const forms = memoryProviderDescriptors();
const always = ["networkTrust", "reasoningLevel", "other"];
function question() {
  const { id, fields } = pick(forms);
  const names = [...new Set([...fields.map(({ key }) => key), ...always])];
  const settings = names.filter(() => Math.random() < 0.6).map((name) => [name, values[name]()]);
  return [id, Object.fromEntries(settings), pick(WORDS)];
}
function told(work) {
  try {
    return work() ?? true;
  } catch (error) {
    return { refused: error.message };
  }
}
const own = ([id, settings, text]) => ({
  check: told(() => assertMemoryProviderSettings(id, settings)),
  label: memoryProviderConnectionLabel(id, settings),
  target: told(() => memoryProviderCredentialTarget(id, settings)),
  private: memoryProviderRequiresPrivateEndpoint(id, settings),
  kept: keptMemoryProviderSettings(id, settings),
  unnamed: knownMemoryProvider(id).decodeLegacyCredentials?.(text) ?? null,
});

const asked = Array.from({ length: Number(rounds) }, question);
const { stdout, status, stderr } = spawnSync(join(built, "examples/memory_settings"), {
  input: asked.map((one) => JSON.stringify(one)).join("\n"),
  maxBuffer: 2 ** 31 - 1,
  encoding: "utf8",
});
if (status !== 0) throw new Error(`the example ended with ${status}: ${stderr}`);
const answers = stdout.trimEnd().split("\n");
let different = 0;
for (const [index, one] of asked.entries()) {
  const [ts, rust] = [JSON.parse(JSON.stringify(own(one))), JSON.parse(answers[index])];
  if (isDeepStrictEqual(ts, rust)) continue;
  different += 1;
  if (different > 10) continue;
  const names = Object.keys(ts).filter((name) => !isDeepStrictEqual(ts[name], rust[name]));
  const shown = (from) => JSON.stringify(names.map((name) => [name, from[name]])).slice(0, 600);
  console.log(
    `DIFFERENT for ${JSON.stringify(one).slice(0, 900)}\n  ts   ${shown(ts)}\n  rust ${shown(rust)}`,
  );
}
console.log(`${asked.length} questions, ${different} different`);
process.exit(different ? 1 : 0);
