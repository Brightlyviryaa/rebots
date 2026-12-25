// Writes content that was added in plain text the way the TypeScript database layer stores it.
//
//   echo '[["message", "id", ["blocks"]]]' | node --import tsx rust/api/parity/seal.mjs
import { text } from "node:stream/consumers";
import { workspace } from "./workspace.mjs";

const db = await workspace("@rakazo/db");
const { prisma, pool } = db.createDb(process.env.DATABASE_URL, { encryptContent: true });
const rows = JSON.parse(await text(process.stdin));
await db.runAsSystem("parity fixtures", async () => {
  for (const [model, id, columns] of rows) {
    const select = Object.fromEntries(columns.map((column) => [column, true]));
    const data = await prisma[model].findUniqueOrThrow({ where: { id }, select });
    await prisma[model].update({ where: { id }, data });
  }
});
await prisma.$disconnect();
await pool.end();
