// Has TypeScript and Rust read the same random agents of other assistants, and prints every
// difference.
//
//   cargo build -p rakazo-imports --example agent_imports
//   node --import tsx imports/parity/agents.mjs target/debug [rounds]
//
// KIND=document|openclaw|hermes|grok|rakazo tries only one kind.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { ADDRESSES, KINDS, pick } from "./made.mjs";

const packages = (path) => import(new URL(`../../../packages/${path}`, import.meta.url).href);
const {
  agentImportSelection,
  agentImportUncheckedByDefault,
  importedInstructions,
  parseAgentImport,
  readAgentImportFolder,
  resolveAgentImportNames,
} = await packages("core/src/agent-import/index.ts");
const { messagingProviderName } = await packages("core/src/messaging/messaging-providers.ts");
const { readAgentImportSettings, readBotExportImportSettings } = await packages(
  "adapters/src/bots/agent-import-settings.ts",
);
const { isCatalogProviderBaseUrl, listPiCatalog } = await packages(
  "adapters/src/runtime/pi/models/pi-models.ts",
);

const [built, rounds = "20000"] = process.argv.slice(2);
const { KIND } = process.env;
const BATCH = 500;
const APPS = ["slack", "telegram", "linq", "discord"];
const catalog = {};
for (const { provider, providerName, id } of listPiCatalog()) {
  const known = catalog[provider] ?? { models: [], addresses: [] };
  known.name = providerName;
  known.models.push(id);
  catalog[provider] = known;
}
for (const [provider, known] of Object.entries(catalog)) {
  known.addresses = ADDRESSES.filter((url) => isCatalogProviderBaseUrl(provider, url));
}

const named = (word) =>
  word
    .split("_")
    .map((part) => part[0].toUpperCase() + part.slice(1))
    .join("");
const need = (it) => {
  const names = it.names && `[${it.names.map((name) => JSON.stringify(name)).join(", ")}]`;
  const inner = names ?? (it.name === undefined ? undefined : JSON.stringify(it.name));
  return named(it.kind) + (inner === undefined ? "" : `(${inner})`);
};
const status = (it) => {
  if (it.kind === "needs_setup") return `NeedsSetup([${it.needs.map(need).join(", ")}])`;
  return it.kind === "unsupported" ? `Unsupported("${it.reason}")` : named(it.kind);
};
const warnings = (all) => `[${all.map(named).join(", ")}]`;

function settingsOf(question, plan) {
  const files = question.files.map(([path, content]) => ({ path, content }));
  const triggers = triggersOf(question);
  let settings = null;
  if (plan.source === "grok_bot" || plan.source === "rakazo") {
    settings = readBotExportImportSettings(files[0], triggers);
  } else if (plan.source !== "document") {
    const options = { includeSecrets: question.withKeys, stdioAllowed: () => question.mayRun };
    settings = readAgentImportSettings(readAgentImportFolder(files, options), options);
  }
  return (
    settings && {
      model: settings.model,
      mcpServers: settings.mcpServers.map((it) => ({
        ...it,
        status: status(it.status),
        warnings: warnings(it.warnings),
      })),
      routines: settings.routines.map(({ title: _title, content: _content, ...it }) => ({
        ...it,
        warnings: warnings(it.warnings),
      })),
      apiKeys: settings.apiKeys,
      skipped: settings.skipped.map((it) => [it.path, named(it.reason)]),
      color: settings.appearance?.color ?? null,
      avatarSet: settings.appearance?.avatarSet ?? null,
    }
  );
}

const triggersOf = (question) => ({
  messageProviders: question.apps.map(([id]) => id),
  email: question.email,
});

function typescript(question) {
  const files = question.files.map(([path, content]) => ({ path, content }));
  const plan = parseAgentImport(files, Object.fromEntries(question.siblings), triggersOf(question));
  if ("error" in plan) return null;
  const taken = { spaceMemoryPaths: question.notes, skillNames: question.skills };
  const renamed = resolveAgentImportNames(plan, taken);
  const usual = agentImportSelection(renamed, {
    unchecked: new Set(agentImportUncheckedByDefault(renamed)),
    destinations: {},
    modelUsable: false,
  });
  const memory = usual.memory.map((it) => [it.id, it.destination === "bot"]);
  const answer = { plan, renamed, usual: [usual.instructions, memory, usual.skills] };
  const instructions = importedInstructions(plan.source, plan.instructions);
  // Goes through JSON once, as the answer of Rust did.
  return JSON.parse(JSON.stringify([answer, settingsOf(question, plan), instructions]));
}

function ask() {
  const kind = KIND ?? pick(Object.keys(KINDS));
  const { files, siblings = [] } = KINDS[kind]();
  const apps = APPS.filter(() => pick([true, false]));
  return {
    files,
    siblings,
    apps: apps.map((id) => [id, messagingProviderName(id)]),
    email: pick([true, false]),
    withKeys: pick([true, false]),
    mayRun: pick([true, true, false]),
    notes: pick([[], ["MEMORY.md"], ["memory.MD", "USER.md", "MEMORY-2.md"]]),
    skills: pick([[], ["Deploy"], ["deploy ", "a", "a-2", "notes"]]),
  };
}

/** Lines that end with a line feed only: a text may hold any other line break. */
async function* linesOf(stream) {
  let rest = "";
  for await (const part of stream.setEncoding("utf8")) {
    const lines = (rest + part).split("\n");
    rest = lines.pop();
    yield* lines;
  }
}

const rust = spawn(join(built, "examples/agent_imports"), { stdio: ["pipe", "pipe", "inherit"] });
const answers = linesOf(rust.stdout);
rust.stdin.write(`${JSON.stringify(catalog)}\n`);

/** The first place where two values differ. */
function differing(one, other, path = "") {
  const both = [one, other].every((value) => value && typeof value === "object");
  if (!both) return `${path}: ${JSON.stringify(one)} <> ${JSON.stringify(other)}`;
  for (const key of new Set([...Object.keys(one), ...Object.keys(other)])) {
    if (!isDeepStrictEqual(one[key], other[key])) {
      return differing(one[key], other[key], `${path}.${key}`);
    }
  }
  return `${path}: nothing`;
}

let different = 0;
const found = {};
for (let done = 0; done < Number(rounds); done += BATCH) {
  const questions = Array.from({ length: BATCH }, ask);
  rust.stdin.write(`${questions.map((it) => JSON.stringify(it)).join("\n")}\n`);
  for (const question of questions) {
    const { value: line } = await answers.next();
    const expected = typescript(question);
    const answer = JSON.parse(line);
    const source = expected?.[0].plan.source ?? "none";
    found[source] = (found[source] ?? 0) + 1;
    if (isDeepStrictEqual(expected, answer)) continue;
    different += 1;
    if (different > 10) continue;
    console.log(`\nDIFFERENT ${JSON.stringify(question).slice(0, 3_000)}`);
    console.log(differing(expected, answer).slice(0, 1_500));
  }
}
rust.stdin.end();
await once(rust, "exit");
console.log(`${rounds} agents, ${different} different, sources ${JSON.stringify(found)}`);
process.exitCode = different ? 1 : 0;
