import { ago } from "../world.mjs";

export async function seed(world) {
  await world.confirm("ann", "ann", ago(-1));
  const bot = (name, person, extra) => world.bot(`hooks-${name}`, person, "home", extra);
  await bot("ann", "ann", {});
  await bot("kept", "ann", {});
  await bot("bob", "bob", {});
  await bot("private", "ann", { conversationMode: "private" });
  await bot("hidden", "ann", { access: "selected" });
  await bot("gone", "ann", { archivedAt: new Date() });
  await bot("odd", "ann", { webhookSecretId: world.id("hooks-lost") });
}

const call = (path, as, bot, extra = {}) => ({
  call: `bots/${path}WebhookSecret`,
  as,
  name: `bots/${path}WebhookSecret ${as} ${bot}${extra.crossed ? " crossed" : ""}`,
  input: (world) => ({ botId: world.id(`hooks-${bot}`) }),
  ...extra,
});
const same = (world, { secret }) => {
  if (secret !== world.saved.secret) throw new Error("another key than the one that was made");
};

export const steps = [
  call("ensure", "bob", "ann"),
  call("reveal", "ann", "ann"),
  call("ensure", "ann", "ann", {
    save: (world, answer) => {
      world.saved.secret = answer.secret;
    },
  }),
  call("ensure", "ann", "ann"),
  call("ensure", "bob", "ann"),
  call("reveal", "ann", "ann", { save: same }),
  call("reveal", "ann", "ann", { save: same, crossed: true }),
  call("rotate", "ann", "ann", {
    save: (world, answer) => {
      if (answer.secret === world.saved.secret) throw new Error("the key did not change");
      world.saved.secret = answer.secret;
    },
  }),
  call("reveal", "ann", "ann", { save: same, crossed: true }),
  call("rotate", "ann", "kept"),
  call("rotate", "bob", "ann"),
  call("reveal", "bob", "ann"),
  call("rotate", "bob", "bob"),
  call("reveal", "bob", "bob"),
  call("reveal", "ann", "odd"),
  call("ensure", "ann", "odd"),
  ...["ensure", "rotate", "reveal"].flatMap((path) => [
    call(path, "ann", "gone"),
    call(path, "bob", "hidden"),
    call(path, "cat", "ann"),
    call(path, "bob", "private"),
  ]),
  call("ensure", "ann", "private"),
];

export const tables = ["secrets", "bots", "threads", "audit_events"];
