import { HIDDEN_PRODUCT_CHANGELOG_IDS, PRODUCT_CHANGELOG } from "@rakazo/core";
import { afterAll, expect, it, vi } from "vitest";
import { DECISION_MODEL_SPECS } from "./approvals/decision-specs.js";
import type { DecisionModelSpec } from "./approvals/model-descriptor.js";
import { computerProviders } from "./computers/computer-providers.js";
import type { ModelProviderDefinition } from "./models/model-provider-registry.js";
import { modelProviders } from "./models/model-provider-registry.js";
import type { PiCatalogEntry } from "./runtime/pi/models/pi-models.js";
import { hiddenCatalogModel, listPiCatalog } from "./runtime/pi/models/pi-models.js";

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

/** The fields a provider's models share, once, and then each model on a line of its own. */
function provider(entries: PiCatalogEntry[]) {
  const fields = (own: boolean) => (entry: PiCatalogEntry) =>
    Object.fromEntries(Object.entries(entry).filter(([name]) => OWN.has(name) === own));
  const models = entries.map((entry) =>
    JSON.stringify({ ...fields(true)(entry), hidden: hiddenCatalogModel(entry) || undefined }),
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

it("gives the Rust backend what it needs to know about each provider", async () => {
  const facts = {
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
        },
      ]),
    ),
    decisionModels: DECISION_MODEL_SPECS.map((model) => ({
      provider: model.provider,
      ids: [model.id, ...(model.aliases ?? [])],
      keyEnv: keySetting(model),
    })),
    models: Object.fromEntries(
      Object.entries<ModelProviderDefinition>(modelProviders).map(([id, definition]) => [
        id,
        {
          deployment: definition.deployment,
          hostCredentials: definition.hostCredentials,
          preserveModelOrder: definition.preserveModelOrder,
          requiresHostConfiguration: definition.requiresHostConfiguration,
          reviewModel: definition.reviewModel,
          signIn: definition.signIn && {
            lifetimeMs: definition.signIn.lifetimeMs,
            warnBeforeMs: definition.signIn.warnBeforeMs,
          },
        },
      ]),
    ),
  };
  await expect(`${JSON.stringify(facts, null, 2)}\n`).toMatchFileSnapshot(
    `${FOLDER}/providers.json`,
  );
});
