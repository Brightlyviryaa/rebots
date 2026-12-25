// Runs one scheduled update now and prints how it went. `compare.mjs` bundles it and says where
// `updater` is.
import { createUpdaterApp } from "updater/index.js";
import { applyStableUpdate } from "updater/schedule.js";
import { resolveUpdaterConfig } from "updater/updater-logic.js";

const config = resolveUpdaterConfig(process.env);
const app = createUpdaterApp(config);
let error: string | null = null;
try {
  await applyStableUpdate(app);
} catch (failure) {
  error = (failure as Error).message;
}
const headers = { authorization: `Bearer ${config.token}` };
const state = await (await app.request("/state", { headers })).json();
console.log(JSON.stringify({ error, state }));
