// Files on the disk that both APIs share, by names that tell them apart.
import { createHash } from "node:crypto";
import { mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const folder = (world, space) => join(world.data, "artifacts", world.id(space));

/** Keeps a file for `space`, and answers its key. */
export function keep(world, space, name) {
  const hash = createHash("sha256").update(world.id(name)).digest("hex");
  const part = (from, length) => hash.slice(from, from + length);
  const key = `${part(0, 8)}-${part(8, 4)}-4${part(12, 3)}-a${part(15, 3)}-${part(18, 12)}`;
  mkdirSync(folder(world, space), { recursive: true });
  writeFileSync(join(folder(world, space), key), name);
  world.keptFiles ??= new Map();
  world.keptFiles.set(key, name);
  return key;
}

/** The names of the files that are left. */
export const left = (world, space) =>
  readdirSync(folder(world, space))
    .map((key) => world.keptFiles.get(key) ?? "unknown")
    .sort();
