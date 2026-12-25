// Writes content that was added in plain text the way the TypeScript database layer stores it.
//
//   echo '[["message", "id", ["blocks"]]]' | node --import tsx rust/api/parity/seal.mjs
//
// ["newKey", "space id"] gives a Space another key, for what comes after it, and
// ["open", "memoryDocument", "content", "start of a space id"] prints what is stored there.
import { text } from "node:stream/consumers";
import { workspace } from "./workspace.mjs";

const db = await workspace("@rakazo/db");
const { prisma, pool } = db.createDb(process.env.DATABASE_URL, { encryptContent: true });
const rows = JSON.parse(await text(process.stdin));
await db.runAsSystem("parity fixtures", async () => {
  for (const [model, id, ...rest] of rows) {
    if (model === "newKey") {
      await db.contentEncryptionOf(prisma).ring.rotate(id);
      continue;
    }
    if (model === "open") {
      const [column, space] = rest;
      const spaceId = { startsWith: space };
      const found = await prisma[id].findMany({
        where: id === "message" ? { thread: { spaceId } } : { spaceId },
        orderBy: [
          { createdAt: "asc" },
          ...(id === "message" || id === "event" ? [{ seq: "asc" }] : []),
        ],
        select: { [column]: true },
      });
      console.log(JSON.stringify(found.map((row) => row[column])));
      continue;
    }
    const [columns] = rest;
    const select = Object.fromEntries(columns.map((column) => [column, true]));
    const data = await prisma[model].findUniqueOrThrow({ where: { id }, select });
    await prisma[model].update({ where: { id }, data });
  }
});
await prisma.$disconnect();
await pool.end();
