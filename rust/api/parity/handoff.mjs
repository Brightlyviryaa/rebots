// Loaded into the TypeScript API before it starts: it hands every run on, as the Rust API does,
// instead of starting it itself. What would run is the worker's to compare.
import { workspace } from "./workspace.mjs";

const { RunStarter } = await workspace("@rakazo/adapters");
RunStarter.prototype.attach = () => {};
