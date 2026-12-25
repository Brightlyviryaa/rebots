import { expect, it } from "vitest";
import { CONNECTOR_LABELS } from "./integration-inventory.js";

// The Rust backend (`rust/api`) names the same apps. After changing them, run this file with
// `vitest -u`.
it("gives the Rust backend the names of known apps", async () => {
  await expect(`${JSON.stringify(CONNECTOR_LABELS, null, 2)}\n`).toMatchFileSnapshot(
    "../../../../rust/api/generated/connector-labels.json",
  );
});
