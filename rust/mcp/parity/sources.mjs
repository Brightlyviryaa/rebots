import { createRequire } from "node:module";
import { differences, each, rust, same } from "./bench.mjs";
import { described, introspected, settled } from "./source-descriptions.mjs";
import { random } from "./wrong.mjs";

// Describes APIs in ways chosen at random, some of them wrong, and compares what each side
// makes of them: what the tools take, how they are asked, or why there are none.
//
//   node --import tsx rust/mcp/parity/sources.mjs <example api_sources> [count] [first]

const [program, count = 10_000, first = 1] = process.argv.slice(2);
const { SHOW } = process.env;
const adapters = new URL("../../../packages/adapters/", import.meta.url);
const own = (path) => import(new URL(`src/integrations/${path}`, adapters).href);
const { stringify } = createRequire(new URL("package.json", adapters))("yaml");
const { prepareApiInstall, verifyMcpInstall } = await own("installed-connectors.ts");
const { prepareGraphqlInstall } = await own("graphql-connectors.ts");

/** Answers any request with this text. */
const gives = (text) => ({
  fetch: async () => new Response(text),
  resolveHostname: async () => [{ address: "192.0.2.1", family: 4 }],
  proxyFor: () => undefined,
});
const SETUP = "ConnectionSetupError";

async function typescript({ do: kind, source, text, config }) {
  // What it takes and answers is JSON, which is all that is looked at here.
  const given = { source, config, credential: "c0vert", allowPrivateEndpoint: true };
  try {
    if (kind === "server") {
      const refused = new Error("asked");
      const remote = { ...gives(""), fetch: () => Promise.reject(refused) };
      const parsed = await verifyMcpInstall({ ...given, remote }).catch((error) => {
        if (error.name === SETUP) throw error;
        return undefined;
      });
      return parsed;
    }
    const prepare = kind === "graphql" ? prepareGraphqlInstall : prepareApiInstall;
    const answer = await prepare({ ...given, remote: gives(text) });
    return { source: answer.source, config: JSON.stringify(answer.config) };
  } catch (error) {
    return { failed: error.name === SETUP ? "setup" : "Error", message: error.message };
  }
}

/** The parts of a text that is JSON, so that only those that differ are shown. */
function opened(answer) {
  try {
    const { config, message, ...rest } = answer;
    return {
      ...rest,
      config: config && JSON.parse(config),
      message: message && JSON.parse(message),
    };
  } catch {
    return answer;
  }
}

const client = rust(program);
const seen = {};
const seeds = Array.from({ length: Number(count) }, (_, index) => Number(first) + index);
await each(seeds, 32, async (seed) => {
  const pick = random(seed);
  const kind = ["openapi", "openapi", "graphql", "settings"][pick(4)];
  const source = "https://api.test/v1/openapi.json";
  const it = { name: `${seed}`, do: kind, source, config: {} };
  if (kind === "openapi") {
    const document = described(pick);
    // One of the ways to write it that can also share its parts.
    it.text = pick(4) ? JSON.stringify(document) : stringify(document);
    it.config.openApi = true;
  }
  if (kind === "graphql") it.text = JSON.stringify(introspected(pick));
  if (kind === "settings") it.config = settled(pick);
  const ts = await typescript(it);
  const answer = await client.ask(it);
  // What JavaScript says where it finds a value of another kind is its own.
  if (ts.failed === "Error" && kind === "graphql") return;
  if (SHOW) console.log(it.name, JSON.stringify(ts).slice(0, 2_000));
  // Its order counts as well, since what is kept is told apart by its text.
  if (ts.config !== answer.config) same(it.name, `${kind} order`, ts.config, answer.config);
  same(it.name, kind, opened(ts), opened(answer));
  const what = `${kind} ${ts.failed ? `${ts.failed}: ${ts.message.slice(0, 40)}` : "read"}`;
  seen[what] = (seen[what] ?? 0) + 1;
});
await client.end();
if (SHOW) console.log(seen);
const read = Object.entries(seen).filter(([what]) => what.endsWith(" read"));
console.log(`${count} sources, ${JSON.stringify(read)}, ${differences.count} different`);
process.exit(differences.count ? 1 : 0);
