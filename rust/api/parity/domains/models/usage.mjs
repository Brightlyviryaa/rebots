import { DAY, NOW } from "../../world.mjs";

const HOUR = DAY / 24;

export async function seed(world) {
  await world.bot("usage-one", "ann");
  await world.bot("usage-two", "bob", "home", { name: "Two" });
  await world.thread("usage-thread", "usage-one");
  await world.insert("bot_deletions", {
    id: world.id("usage-deleted"),
    spaceId: world.id("home"),
    name: "Deleted",
    deletedByUserId: world.id("ann"),
    memoriesPreserved: false,
  });
  const routine = (name, extra = {}) =>
    world.insert("routines", {
      id: world.id(`usage-${name}`),
      spaceId: world.id("home"),
      botId: world.id("usage-one"),
      userId: world.id("ann"),
      name,
      prompt: "Hello",
      crons: [],
      updatedAt: new Date(NOW),
      ...extra,
    });
  await routine("daily");
  await routine("weekly");
  const run = (name, extra) => world.run(name, "usage-one", "usage-thread", "ann", extra);
  await run("usage-run-1", { routineId: world.id("usage-daily") });
  await run("usage-run-2", { delegatedFromRunId: world.id("usage-run-1") });
  await run("usage-run-3", { delegatedFromRunId: world.id("usage-run-2") });
  await run("usage-run-4", { routineId: world.id("usage-weekly") });
  await run("usage-run-5", {});
  // Two runs that name each other must not go round for ever.
  await run("usage-run-6", { delegatedFromRunId: world.id("usage-run-7") });
  await run("usage-run-7", { delegatedFromRunId: world.id("usage-run-6") });
  let number = 0;
  const used = (ago, model, tokens, extra = {}) =>
    world.insert("usage_records", {
      id: world.id(`usage-${number++}`),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      provider: model.split("/")[0],
      model: model.split("/")[1],
      inputTokens: tokens,
      outputTokens: tokens && tokens * 2,
      totalTokens: tokens && tokens * 3,
      // The database adds up fractions in any order, so only exact ones come out alike.
      costUsd: tokens && tokens / 512,
      createdAt: new Date(NOW - ago - number),
      ...extra,
    });
  const of = (name, bot = "usage-one") => ({ runId: world.id(name), botId: world.id(bot) });
  for (let day = 0; day < 100; day += 3)
    await used(day * DAY, "one/a", 10 + day, of("usage-run-1"));
  await used(HOUR, "one/b", 1_000, {
    ...of("usage-run-2"),
    cacheReadTokens: 5,
    cacheWriteTokens: 1,
    cacheWrite1hTokens: 2,
    reasoningTokens: 3,
    costSource: "catalog",
    pricingVersion: "1",
    usageSource: "provider",
    callId: world.id("call"),
    operationId: "operation",
    agentId: "agent",
  });
  await used(5 * HOUR, "one/b", 7, { ...of("usage-run-3"), cacheReadTokens: 0 });
  await used(6 * HOUR, "one/c", null, { ...of("usage-run-4"), cacheReadTokens: 0 });
  await used(30 * HOUR, "one/c", 0, of("usage-run-4"));
  await used(31 * HOUR, "one/c", 33, { ...of("usage-run-4"), costUsd: null });
  await used(3 * DAY, "two/a", 90, { ...of("usage-run-5", "usage-two"), totalTokens: null });
  await used(3 * DAY, "two/a", 91, { ...of("usage-helper"), parentRunId: world.id("usage-run-6") });
  await used(4 * DAY, "two/image", null, { ...of("usage-run-5"), operationKind: "image" });
  const priced = { ...of("usage-run-5"), operationKind: "video", costUsd: 0.25 };
  await used(4 * DAY, "two/video", null, priced);
  await used(5 * DAY, "two/video", null, { ...priced, costUsd: null });
  await used(6 * DAY, "two/d", 60, { botId: world.id("usage-deleted") });
  await used(6 * DAY, "two/d", 61, { botId: world.id("usage-unknown"), parentRunId: "" });
  await used(6 * DAY, "two/d", 1, { fundingSource: "deployment" });
  await used(6 * DAY, "two/e", 5, { userId: world.id("bob") });
  await used(6 * DAY, "two/e", null, { userId: world.id("bob"), operationKind: "image" });
  await used(2 * DAY, "one/a", 44, { spaceId: world.id("paused") });
  await used(2 * DAY, "one/a", 45, { spaceId: world.id("away") });
  await used(2 * DAY, "one/a", 46, { spaceId: world.id("private") });
}

const live = (world, timezone) =>
  world.owner.query(`UPDATE "user" SET "timezone" = $2 WHERE "id" = $1`, [
    world.id("ann"),
    timezone,
  ]);
const breakdown = (input, extra = {}) => ({
  call: "usage/breakdown",
  name: `breakdown ${JSON.stringify(input)} ${JSON.stringify(extra)}`,
  as: "ann",
  input: (world) => {
    const { bot, space, ...rest } = input;
    if (bot) rest.botId = world.id(bot);
    if (space) rest.spaceId = world.id(space);
    return rest;
  },
  ...extra,
});

export const steps = [
  { call: "usage/list", as: "ann" },
  { call: "usage/list", as: "bob" },
  { call: "usage/list", as: "cat" },
  { call: "usage/summary", as: "ann" },
  { call: "usage/summary", as: "bob" },
  { call: "usage/summary", as: "cat" },
  breakdown({}),
  breakdown({ range: "today" }),
  breakdown({ range: "7d" }),
  breakdown({ range: "all" }),
  breakdown({ range: "all", model: "b" }),
  breakdown({ range: "all", provider: "two" }),
  breakdown({ range: "all", provider: "two", model: "image" }),
  breakdown({ provider: "three" }),
  breakdown({ range: "all", provider: "three" }),
  breakdown({ range: "all", bot: "usage-two" }),
  breakdown({ range: "7d", botId: null, space: "home" }),
  breakdown({ range: "7d", space: "away" }),
  breakdown({ range: "7d", space: "private" }),
  ...["America/New_York", "Pacific/Kiritimati", "Africa/Cairo", "Mars/Base"].map((timezone) =>
    breakdown({ range: "all" }, { name: timezone, before: (world) => live(world, timezone) }),
  ),
  breakdown({ range: "all" }, { as: "bob" }),
  breakdown({ range: "all" }, { as: "cat" }),
  breakdown({ range: "ever" }),
  breakdown({ model: "" }),
];
export const tables = [];
