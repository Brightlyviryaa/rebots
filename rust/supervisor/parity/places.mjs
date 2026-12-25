import { mkdtempSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

/** Where both supervisors keep the homes of the bots, for one run. */
export const data = realpathSync(mkdtempSync(join(tmpdir(), "supervisor-parity-")));
