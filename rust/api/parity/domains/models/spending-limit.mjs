import { ago } from "../../world.mjs";

export async function seed(world) {
  await world.owner.query(`UPDATE "user" SET "timezone" = 'Asia/Jakarta' WHERE "id" = $1`, [
    world.id("ann"),
  ]);
  for (const [bot, space] of [
    ["bot-home", "home"],
    ["bot-private", "private"],
  ])
    await world.insert("bots", {
      id: world.id(bot),
      spaceId: world.id(space),
      userId: world.id("cat"),
      name: `Bot ${bot}`,
      color: "blue",
      updatedAt: new Date(),
    });
}

const get = { call: "spendingLimit/get", as: "ann" };
const set = { call: "spendingLimit/set", as: "ann" };
const limit = (amount, currency, period) => ({ limit: { amount, currency, period } });
const stored = (person, values) => async (world) => {
  await world.owner.query(`DELETE FROM "spending_limits" WHERE "userId" = $1`, [world.id(person)]);
  await world.insert("spending_limits", {
    userId: world.id(person),
    startsAt: ago(3),
    updatedAt: new Date(0),
    ...values,
  });
};

export const steps = [
  { ...get, name: "nothing to pay with" },
  {
    ...get,
    name: "a card",
    before: (world) =>
      world.insert("vault_credentials", {
        id: world.id("card"),
        userId: world.id("ann"),
        name: "Card",
        origin: "",
        auth: { type: "card" },
        ciphertext: "x",
        updatedAt: new Date(),
      }),
  },
  {
    ...get,
    name: "a wallet",
    as: "bob",
    before: (world) =>
      world.insert("payment_wallets", {
        id: world.id("wallet"),
        userId: world.id("bob"),
        provider: "link",
        status: "connected",
        ciphertext: "x",
        updatedAt: new Date(),
      }),
  },
  { ...set, input: limit(5_000, "usd", "day") },
  {
    ...get,
    name: "with payments",
    before: async (world) => {
      for (const [index, [age, currency, bot, releasedAt]] of [
        [0, "usd", "bot-home"],
        [0.001, "usd", "bot-private"],
        [0.002, "eur", "missing"],
        [0.003, "usd", "bot-home", new Date()],
        [1.5, "usd", "bot-home"],
        [8, "usd", "bot-home"],
        [40, "usd", "bot-home"],
      ].entries())
        await world.insert("payments", {
          id: world.id(`payment-${index}`),
          operationKey: world.id(`payment-${index}`),
          userId: world.id("ann"),
          spaceId: world.id("home"),
          botId: world.id(bot),
          threadId: "thread",
          site: "shop.example",
          amount: 100 + 10 ** index,
          currency,
          releasedAt,
          createdAt: ago(age),
        });
    },
  },
  ...["week", "month", "none", "none", "day"].map((period) => ({
    ...set,
    name: `per ${period}`,
    input: limit(6_000, "usd", period),
  })),
  { ...set, name: "in euros", input: limit(6_000, "eur", "month") },
  { call: "spendingLimit/payments", as: "ann" },
  { call: "spendingLimit/payments", name: "bob's payments", as: "bob" },
  {
    ...get,
    name: "an amount no release allows",
    as: "bob",
    before: stored("bob", { amount: -5, currency: "usd", period: "week" }),
  },
  {
    ...get,
    name: "a currency no release knows",
    as: "bob",
    before: stored("bob", { amount: 500_000_000, currency: "xyz", period: "year" }),
  },
  ...[
    limit(0, "usd", "day"),
    limit(1.5, "usd", "day"),
    limit(5, "xyz", "day"),
    { limit: 5 },
    {},
  ].map((input) => ({ ...set, name: `refused ${JSON.stringify(input)}`, input })),
  {
    ...set,
    name: "removed",
    input: { limit: null },
    headers: { "x-forwarded-for": "203.0.113.9", "user-agent": "Parity/1 (Linux)" },
  },
  {
    ...set,
    name: "removed again",
    input: { limit: null },
    headers: { "x-forwarded-for": "6.6.6.6, 203.0.113.9, 127.0.0.1" },
  },
];

export const tables = ["spending_limits", "payments", "audit_events", "security_events"];
