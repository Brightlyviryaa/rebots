// Computers of bots, and who works on them.
import { ago, NOW } from "./world.mjs";

/** The computer `name` in `space`: the bot's of that name, unless `extra` says otherwise. */
export const computer = (world, space, person, name, extra = {}) =>
  world.insert("computers", {
    id: world.id(`computer-${name}`),
    spaceId: world.id(space),
    userId: world.id(person),
    kind: "docker",
    scope: "dedicated",
    scopeKey: `bot:${world.id(name)}`,
    homeKey: world.id(name),
    updatedAt: ago(1),
    ...extra,
  });

/** Has a run of the bot hold it. */
export const lease = (world, name, bot, run, extra = {}) =>
  world.insert("computer_execution_leases", {
    id: world.id(`lease-${name}-${bot}`),
    computerId: world.id(`computer-${name}`),
    botId: world.id(bot),
    runId: world.id(run),
    fence: 3,
    expiresAt: new Date(NOW + 600_000),
    updatedAt: ago(1),
    ...extra,
  });

export const queries = {
  // A saved home gets a name of its own.
  computers: `SELECT to_jsonb(computer) - 'homeRevision' AS row FROM "computers" AS computer WHERE computer."spaceId" LIKE $1`,
  leases: `SELECT to_jsonb(lease) - 'expiresAt' || jsonb_build_object('left', lease."expiresAt" > '1970-01-01')
    AS row FROM "computer_execution_leases" AS lease WHERE lease."computerId" LIKE $1`,
};
