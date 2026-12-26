import type { Api, Model } from "@earendil-works/pi-ai";
import { getSupportedThinkingLevels } from "@earendil-works/pi-ai";
import {
  BOT_TEMPLATES,
  CURATED_SKILL_PACKS,
  HIDDEN_PRODUCT_CHANGELOG_IDS,
  MCP_SOURCE_PRESETS,
  mcpAppLogo,
  mcpEndpointRequiresOAuthClient,
  PRODUCT_CHANGELOG,
} from "@rakazo/core";
import { afterAll, expect, it, vi } from "vitest";
import { DECISION_MODEL_SPECS } from "./approvals/decision-specs.js";
import type { DecisionModelSpec } from "./approvals/model-descriptor.js";
import { agentClis } from "./cli-models/agent-clis.js";
import { computerProviders } from "./computers/computer-providers.js";
import type { MediaModelList } from "./media/media-models.js";
import { memoryProviderDescriptors } from "./memory/memory-provider-factory.js";
import { knownMemoryProvider } from "./memory/memory-providers.js";
import {
  deploymentMessagingCodecs,
  deploymentMessagingDescriptor,
} from "./messaging/deployment-messaging-codecs.js";
import type { ModelProviderDefinition } from "./models/model-provider-registry.js";
import { modelProviders } from "./models/model-provider-registry.js";
import { piBuiltinModels } from "./runtime/pi/models/pi-builtin-models.js";
import { liveModelSiblings } from "./runtime/pi/models/pi-live-model.js";
import { applyPiModelCompatibility } from "./runtime/pi/models/pi-model-compat.js";
import type { PiCatalogEntry } from "./runtime/pi/models/pi-models.js";
import {
  catalogProviderBaseUrls,
  catalogProviderProbeBaseUrl,
  hiddenCatalogModel,
  listPiCatalog,
} from "./runtime/pi/models/pi-models.js";
import { BUILTIN_AGENT_SKILLS } from "./tools/builtin-skills.prompt.js";
import { resolveBundledSkillPack } from "./tools/curated-skills.prompt.js";

const FOLDER = "../../../rust/api/generated";
// What the environment adds to the catalog, which the Rust backend works out itself.
const FROM_ENVIRONMENT = [
  "MODEL_CREDIT_OFFERINGS",
  "PI_DEFAULT_MODEL",
  "RAKAZO_LOCAL_MODELS",
  "RAKAZO_MODEL_PROVIDER_ALLOWLIST",
];
const OWN: ReadonlySet<string> = new Set([
  "id",
  "label",
  "recommended",
  "reasoning",
  "thinkingLevels",
  "images",
  "contextWindow",
  "maxTokens",
]);

for (const name of FROM_ENVIRONMENT) vi.stubEnv(name, "");
afterAll(() => vi.unstubAllEnvs());

const builtin = piBuiltinModels();
const THINKING = ["off", "minimal", "low", "medium", "high"];

/** What a model the catalog does not list takes from this one when it is the closest to it. */
function like(entry: PiCatalogEntry, sibling: Model<Api> | undefined) {
  if (!sibling) return undefined;
  const levels = getSupportedThinkingLevels({ ...sibling, reasoning: true });
  const own = {
    reasoning: sibling.reasoning,
    images: sibling.input.includes("image"),
    contextWindow: sibling.contextWindow,
    maxTokens: sibling.maxTokens,
  };
  const other = Object.entries(own).filter(
    ([name, value]) => entry[name as keyof PiCatalogEntry] !== value,
  );
  const usual = entry.reasoning ? entry.thinkingLevels : THINKING;
  return {
    ...Object.fromEntries(other),
    ...(String(levels) === String(usual) ? {} : { thinkingLevels: levels }),
  };
}

/** The fields a provider's models share, once, and then each model on a line of its own. */
function provider(entries: PiCatalogEntry[]) {
  const id = entries[0]!.provider;
  const running = liveModelSiblings(applyPiModelCompatibility(piBuiltinModels()), id);
  const siblings = new Map(running.map((model) => [model.id, model]));
  // The first of the closest ones counts, so both lists need the same order.
  expect([...siblings.keys()]).toEqual(
    entries.flatMap((entry) => (siblings.has(entry.id) ? [entry.id] : [])),
  );
  // A model whose protocol is adjusted for a run describes others to runs, not to pickers.
  const shown = new Map(liveModelSiblings(builtin, id).map((model) => [model.id, model]));
  expect([...siblings.keys()]).toEqual(expect.arrayContaining([...shown.keys()]));
  const fields = (own: boolean) => (entry: PiCatalogEntry) =>
    Object.fromEntries(Object.entries(entry).filter(([name]) => OWN.has(name) === own));
  const models = entries.map((entry) =>
    JSON.stringify({
      ...fields(true)(entry),
      hidden: hiddenCatalogModel(entry) || undefined,
      like: like(entry, shown.get(entry.id) ?? siblings.get(entry.id)),
      likeInRuns: (siblings.has(entry.id) && !shown.has(entry.id)) || undefined,
    }),
  );
  const shared = JSON.stringify(fields(false)(entries[0]!));
  return `${shared.slice(0, -1)},"models":[\n${models.join(",\n")}\n]}`;
}

/** The setting a decision model takes its key from on this server. */
function keySetting({ deploymentApiKey }: DecisionModelSpec): string | undefined {
  let asked: string | undefined;
  const settings = new Proxy<NodeJS.ProcessEnv>({} as NodeJS.ProcessEnv, {
    get(_, name) {
      asked = String(name);
      return undefined;
    },
  });
  deploymentApiKey(settings);
  return asked;
}

// The Rust backend (`rust/api`) keeps the same lists. After changing one, run this file with
// `vitest -u`.
it("gives the Rust backend the model catalog", async () => {
  const entries = listPiCatalog();
  const providers = [...new Set(entries.map((entry) => entry.provider))];
  const lines = providers.map((id) => provider(entries.filter((entry) => entry.provider === id)));
  await expect(`[\n${lines.join(",\n")}\n]\n`).toMatchFileSnapshot(`${FOLDER}/models.json`);
});

/** The pictures and videos a member's connection makes. OpenRouter's lists change, so it is asked. */
async function mediaOf(id: string, { media }: ModelProviderDefinition) {
  if (!media) return undefined;
  const listed = async (list: MediaModelList | undefined) =>
    list && {
      default: list.defaultModel,
      models: id === "openrouter" ? undefined : await list.models(),
    };
  const ids = listPiCatalog().filter((entry) => entry.provider === id);
  return {
    images: await listed(media.images),
    video: await listed(media.video),
    mainModels: ids.map((entry) => entry.id).filter((model) => media.supportsMainModel?.(model)),
  };
}

it("gives the Rust backend the built-in skills", async () => {
  await expect(`${JSON.stringify(BUILTIN_AGENT_SKILLS, null, 2)}\n`).toMatchFileSnapshot(
    `${FOLDER}/skills.json`,
  );
});

it("gives the Rust backend the bot templates", async () => {
  await expect(`${JSON.stringify(BOT_TEMPLATES, null, 2)}\n`).toMatchFileSnapshot(
    `${FOLDER}/bot-templates.json`,
  );
});

it("gives the Rust backend what it needs to know about each provider", async () => {
  const catalogued = [...new Set(listPiCatalog().map((entry) => entry.provider))];
  const lists = catalogued.map((id) => [id, catalogProviderProbeBaseUrl(id)] as const);
  const facts = {
    // Where a provider's own models are, which tells an imported key for it from one for a proxy.
    addresses: Object.fromEntries(catalogued.map((id) => [id, catalogProviderBaseUrls(id)])),
    changelog: {
      known: PRODUCT_CHANGELOG.map((entry) => entry.id),
      hidden: HIDDEN_PRODUCT_CHANGELOG_IDS,
    },
    computers: Object.fromEntries(
      Object.entries(computerProviders).map(([id, { env = {}, capabilities }]) => [
        id,
        {
          required: Object.values(env).flatMap((setting) =>
            setting.required ? [setting.name] : [],
          ),
          offersHostComputer: capabilities.offersHostComputer === true,
          unavailable: capabilities.unavailable === true,
          terminal: capabilities.terminal,
          inPlaceUpdate: capabilities.inPlaceUpdate,
          forceRestart: capabilities.forceRestart,
          runsOnUserMachine: capabilities.runsOnUserMachine,
          screen: capabilities.screen,
        },
      ]),
    ),
    agents: agentClis.map(({ id, label, acceptsImages }) => ({
      id,
      label,
      images: acceptsImages === true,
      connection: (modelProviders as Record<string, ModelProviderDefinition>)[id]?.cliConnection,
    })),
    decisionModels: DECISION_MODEL_SPECS.map((model) => ({
      provider: model.provider,
      ids: [model.id, ...(model.aliases ?? [])],
      keyEnv: keySetting(model),
      catalog: model.catalog && {
        ...model.catalog,
        ...(model.dataRetentionControl ? { dataRetentionControl: true } : {}),
      },
    })),
    // Where a provider lists the models it has now, for a member's key to ask.
    lists: Object.fromEntries(lists.filter(([, url]) => url)),
    models: Object.fromEntries(
      await Promise.all(
        Object.entries<ModelProviderDefinition>(modelProviders).map(async ([id, definition]) => [
          id,
          {
            deployment: definition.deployment,
            hostCredentials: definition.hostCredentials,
            keyCheck: definition.keyCheck && {
              url: definition.keyCheck.url,
              headers: definition.keyCheck.headers(""),
            },
            media: await mediaOf(id, definition),
            preserveModelOrder: definition.preserveModelOrder,
            recommended: definition.recommendedModel,
            requiresHostConfiguration: definition.requiresHostConfiguration,
            reviewModel: definition.reviewModel,
            unserved: definition.unservedModels,
            signIn: definition.signIn && {
              lifetimeMs: definition.signIn.lifetimeMs,
              warnBeforeMs: definition.signIn.warnBeforeMs,
            },
          },
        ]),
      ),
    ),
  };
  await expect(`${JSON.stringify(facts, null, 2)}\n`).toMatchFileSnapshot(
    `${FOLDER}/providers.json`,
  );
});

it("gives the Rust backend the tool servers offered by name", async () => {
  const presets = MCP_SOURCE_PRESETS.map((preset) => {
    // What holds for any address of the server's host, not only for the one offered.
    const host = preset.url ? new URL("/", preset.url).href : null;
    const ownsHost = mcpEndpointRequiresOAuthClient(host);
    return JSON.stringify({
      ...preset,
      ...(mcpEndpointRequiresOAuthClient(preset.url)
        ? { needsClient: ownsHost ? "host" : "address" }
        : {}),
      ...(mcpAppLogo(host) ? { hostLogo: true } : {}),
    });
  });
  await expect(`[\n${presets.join(",\n")}\n]\n`).toMatchFileSnapshot(`${FOLDER}/presets.json`);
});

it("gives the Rust backend the skill packs offered by name", async () => {
  const packs = CURATED_SKILL_PACKS.map((entry) => ({
    entry,
    content: resolveBundledSkillPack(entry.source)?.files[0]?.content,
  }));
  await expect(`${JSON.stringify(packs, null, 2)}\n`).toMatchFileSnapshot(
    `${FOLDER}/skill-packs.json`,
  );
});

it("gives the Rust backend the settings of memory providers", async () => {
  const providers = memoryProviderDescriptors().map((descriptor) => ({
    ...descriptor,
    keptSettings: knownMemoryProvider(descriptor.id)?.settings.keptSettings,
  }));
  await expect(`${JSON.stringify(providers, null, 2)}\n`).toMatchFileSnapshot(
    "../../../rust/memory/generated/providers.json",
  );
});

it("gives the Rust backend the fields of chat apps", async () => {
  const apps = deploymentMessagingCodecs.map(({ provider }) => ({
    provider,
    ...deploymentMessagingDescriptor(provider),
  }));
  await expect(`${JSON.stringify(apps, null, 2)}\n`).toMatchFileSnapshot(
    `${FOLDER}/messaging.json`,
  );
});
