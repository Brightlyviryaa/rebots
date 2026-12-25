import {
  edgeChild,
  edgeLength,
  edgeStart,
  exceptionsRoot,
  labelText,
  nodeFlags,
  rulesRoot,
  // @ts-expect-error The list `tldts` reads has no types of its own.
} from "tldts/dist/es6/src/data/trie.js";
import { expect, it } from "vitest";

/** Every rule under a node, as `suffix flags`: 1 for ICANN's, 2 for the private section's. */
function rules(root: number): string[] {
  const labels: string[] = [];
  for (let edge = 0, offset = 0; edge < edgeLength.length; edge += 1) {
    labels.push(labelText.slice(offset, offset + edgeLength[edge]));
    offset += edgeLength[edge];
  }
  const under = (node: number, suffix: string): string[] => {
    const found = nodeFlags[node] && suffix ? [`${suffix} ${nodeFlags[node]}`] : [];
    for (let edge = edgeStart[node]; edge < edgeStart[node + 1]; edge += 1)
      found.push(...under(edgeChild[edge], suffix ? `${labels[edge]}.${suffix}` : labels[edge]!));
    return found;
  };
  return under(root, "").sort();
}

// The Rust backend (`rust/core/src/sites.rs`) tells sites apart by the same list. After updating
// `tldts`, run this file with `vitest -u`.
it("gives the Rust backend the public suffixes", async () => {
  const lines = [...rules(exceptionsRoot).map((rule) => `!${rule}`), ...rules(rulesRoot)];
  await expect(`${lines.join("\n")}\n`).toMatchFileSnapshot(
    "../../../../rust/core/generated/suffixes.txt",
  );
});
