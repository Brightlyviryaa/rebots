// The database refuses every connection for a while.
const limit = (world, connections) =>
  world.owner.query(`ALTER ROLE "app_login" CONNECTION LIMIT ${connections}`);
const list = { call: "pins/list", as: "ann" };

export const steps = [
  {
    ...list,
    name: "while it is away",
    before: async (world) => {
      await limit(world, 0);
      await world.owner.query(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE usename = 'app_login'",
      );
    },
  },
  { call: "pins/list", name: "nobody, while it is away" },
  { ...list, name: "still away", after: (world) => limit(world, -1) },
  { ...list, name: "back" },
];
