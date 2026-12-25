// Runs one scheduled update now and prints how it went, for `compare.mjs`.
import { createUpdaterApp } from "../../../infra/updater/src/index.js";
import { applyStableUpdate } from "../../../infra/updater/src/schedule.js";
import { resolveUpdaterConfig } from "../../../infra/updater/src/updater-logic.js";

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
