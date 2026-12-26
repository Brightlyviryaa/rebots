import { differences, each, rust, same } from "../../mcp/parity/bench.mjs";
import { random } from "../../mcp/parity/wrong.mjs";
import { REGISTRIES, registry, repository } from "./plugin-repositories.mjs";

// Reads plugins and lists of plugins from a GitHub that is made up at random, and compares what
// each side asks for, what it makes of it, and what it tells people when it cannot be read.
//
//   node --import tsx rust/api/parity/plugins.mjs <example plugins> [count] [first]

const [program, count = 10_000, first = 1] = process.argv.slice(2);
const { SHOW, KIND } = process.env;
const adapters = new URL("../../../packages/adapters/src/integrations/", import.meta.url);
const own = (path) => import(new URL(path, adapters).href);
const connectors = await own("plugin-connectors.ts");
const { createPluginMarketplace } = await own("plugin-marketplace.ts");
const { fetchGitHubRepo, isTransientFetchError, previewPluginInstall } = connectors;
const { installsInPart, pluginPreviewDto, pluginSourceErrorMessage } = connectors;
const FORMATS = {
  "agent-plugins": "AgentPlugins",
  "agent-skills": "Skills",
  claude: "Claude",
  codex: "Codex",
  cursor: "Cursor",
  grok: "Grok",
};

async function typescript({ do: kind, source, preview, registry: at, query, answers }) {
  const asked = new Set();
  const read = async (address, most) => {
    asked.add(address);
    const answer = answers[address];
    if (answer === undefined) throw new Error("Request failed: HTTP 404");
    if (answer.failure) throw new Error(answer.failure);
    if (Buffer.byteLength(answer) > most) throw new Error("Response is too large");
    return answer;
  };
  const work = async () => {
    if (kind === "browse") {
      const { name, path, list, manifest, index = null } = REGISTRIES[at];
      const repository = `https://github.com${path}`;
      const known = { name, repository, path: list, manifest, componentIndex: index };
      const marketplace = createPluginMarketplace(read, [known]);
      await marketplace.warm();
      const { entries, skippedEntries } = await marketplace.catalog(query);
      return [entries, skippedEntries];
    }
    let files;
    const fetcher = async (ref, signal, options) => {
      const read_ = await fetchGitHubRepo(ref, signal, read, options);
      const inside = ref.subdir ? `${ref.subdir}/` : "";
      files = read_.files.map((file) => [
        file.path.slice(inside.length),
        file.content,
        file.blobSha ?? null,
      ]);
      return read_;
    };
    const plugin = await previewPluginInstall({ source, fetcher, previewOnly: preview });
    const { gitUrl, subdir } = plugin.source;
    return {
      files,
      shown: pluginPreviewDto(plugin),
      format: FORMATS[plugin.format],
      partial: installsInPart(plugin),
      old: plugin.legacyDigest ?? null,
      skills: plugin.skills.map((skill) => [skill.content, skill.files ?? {}]),
      headers: plugin.mcpServers.map((server) => Object.entries(server.headers)),
      address: subdir ? `${gitUrl}#${subdir}` : gitUrl,
    };
  };
  const answer = await work().catch((error) => ({
    failed: error.message,
    kind: error.constructor.name,
    told: pluginSourceErrorMessage(error, "otherwise"),
    passes: isTransientFetchError(error),
  }));
  return { answer: JSON.parse(JSON.stringify(answer)), asked: [...asked].sort() };
}

/** What cannot be the same: how JavaScript words what it could not read, and what else was on its
 * way when one answer was wrong. */
function settled(asked, ts, answer) {
  const [one, other] = [ts.answer, answer.answer];
  if (!one.failed || !other?.failed) return;
  delete ts.asked;
  delete answer.asked;
  const { kind } = one;
  delete one.kind;
  if (kind === "SyntaxError") other.failed = one.failed;
  // Nobody is told why a list could not be read.
  if (asked === "browse") for (const said of [one, other]) delete said.told;
  // TypeScript goes on with an answer of another kind until something is missing.
  if (["TypeError", "ZodError"].includes(kind)) ts.answer = answer.answer;
  // The example leaves this to whoever calls it.
  if (/^Plugin subdirectory/.test(one.failed)) ts.answer = answer.answer;
}

const client = rust(program);
const seen = {};
const seeds = Array.from({ length: Number(count) }, (_, index) => Number(first) + index);
await each(seeds, 16, async (seed) => {
  const pick = random(seed);
  const kind = KIND || (pick(3) ? "load" : "browse");
  const it = { name: `${seed}`, do: kind, ...(kind === "load" ? repository : registry)(pick) };
  const ts = await typescript(it);
  const answer = await client.ask(it);
  settled(kind, ts, answer);
  const outcome = ts.answer.failed ? `${kind}: ${ts.answer.failed}`.slice(0, 90) : `${kind}: fine`;
  seen[outcome] = (seen[outcome] ?? 0) + 1;
  same(it.name, kind, ts, answer);
  if (SHOW > 1) console.log(JSON.stringify({ it, ts, answer }, null, 1));
});
await client.end();
if (SHOW) console.log(seen);
const fine = Object.entries(seen).filter(([outcome]) => outcome.endsWith(" fine"));
console.log(`${count} questions, ${JSON.stringify(fine)}, ${differences.count} different`);
process.exit(differences.count ? 1 : 0);
