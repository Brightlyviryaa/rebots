import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

// These scripts belong to no package, so they see the workspace as the API's adapters do.
const { resolve } = createRequire(new URL("../../../packages/adapters/", import.meta.url));

/** What a workspace package exports under this name. */
export const workspace = (name) => import(pathToFileURL(resolve(name)).href);
