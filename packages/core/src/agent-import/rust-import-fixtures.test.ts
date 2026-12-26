import { expect, it } from "vitest";
import { AGENT_IMPORT_PROVIDER_KEYS, PROVIDER_ALIASES } from "./config.js";
import { HERMES_SOUL_DEFAULTS, OPENCLAW_DEFAULTS } from "./stock.js";

// The Rust backend (`rust/imports`) reads imported agents by the same tables. After changing one,
// run this file with `vitest --update=all`.
it("gives the Rust backend what it knows of other assistants", async () => {
  const defaults = Object.entries(OPENCLAW_DEFAULTS).map(([path, texts]) => [path, [...texts]]);
  const tables = {
    keys: AGENT_IMPORT_PROVIDER_KEYS,
    providers: PROVIDER_ALIASES,
    openclaw: Object.fromEntries(defaults),
    hermes: [...HERMES_SOUL_DEFAULTS],
  };
  await expect(`${JSON.stringify(tables, null, 2)}\n`).toMatchFileSnapshot(
    "../../../../rust/imports/generated/assistants.json",
  );
});
