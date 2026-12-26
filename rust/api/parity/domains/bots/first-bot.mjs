// The bot that someone's first Space starts with, and who gets none.

import * as chats from "../../chats.mjs";
import { ago } from "../../world.mjs";
import { choice, connect } from "../models/models.mjs";

/** Each person has a Space of their own, in which this is before they open it. */
const PEOPLE = {
  fresh: () => {},
  set_up: async (world) => {
    await connect(world, "set_up", ["openai", "sk-0", { model: "gpt-5.2" }], 0);
    await choice(world, "set_up", { provider: "openai", modelId: "gpt-5.2", credentialId: 0 });
  },
  named: (_, bot) => bot("chief", { name: "Chief" }),
  keyed: async (_, bot) => {
    await bot("older", { name: "Chief", createdAt: ago(3) });
    await bot("first", { spawnKey: "onboarding:first", createdAt: ago(2) });
  },
  two: async (_, bot) => {
    await bot("later", { name: "Chief", createdAt: ago(2) });
    await bot("older", { name: "Chief", createdAt: ago(3) });
  },
  renamed: (_, bot) => bot("other", { name: "chief" }),
  archived: (_, bot) => bot("chief", { spawnKey: "onboarding:first", archivedAt: ago(1) }),
  deleted: (world) =>
    world.insert("bot_deletions", {
      ...{ id: world.id("deletion"), spaceId: world.id("deleted-space"), name: "x" },
      ...{ deletedByUserId: world.id("deleted"), memoriesPreserved: false },
    }),
  grouped: (world) =>
    world.insert("chat_groups", {
      ...{ id: world.id("only-group"), spaceId: world.id("grouped-space"), name: "x" },
      ...{ userId: world.id("grouped"), updatedAt: ago(1) },
    }),
  // Chatted in another Space of their own, in one they left, and in one of somebody else.
  before: (world) => elsewhere(world, "before", "before"),
  left: (world) => elsewhere(world, "left", "left", false),
  invited: (world) => elsewhere(world, "invited", "named"),
  kept_out: () => {},
};
async function elsewhere(world, person, creator, stays = true) {
  const other = `${person}-other`;
  const extra = { createdByUserId: world.id(creator) };
  await world.space(other, `${person}-org`, stays ? [person] : [], extra);
  await world.bot(`${person}-bot`, person, other);
}

export async function seed(world) {
  for (const person of Object.keys(PEOPLE)) await world.person(person);
  for (const [person, prepare] of Object.entries(PEOPLE)) {
    const [organization, space] = [`${person}-org`, `${person}-space`];
    await world.organization(organization, { [person]: "owner" });
    await world.space(space, organization, [person], {
      ...{ isDefault: true, createdByUserId: world.id(person) },
    });
    await world.session(person, person, organization);
    await prepare(world, async (name, extra) => {
      await world.bot(`${person}-${name}`, person, space, extra);
      const of = { spaceId: world.id(space), userId: world.id(person) };
      await world.thread(`${person}-${name}-chat`, `${person}-${name}`, of);
    });
  }
  await world.insert("space_policies", {
    ...{ spaceId: world.id("kept_out-space"), membersCreateBots: false, updatedAt: ago(1) },
  });
}

const first = (as, extra) => ({
  call: "onboarding/firstBot",
  name: `firstBot ${as}`,
  as,
  input: {},
  ...extra,
});
export const steps = [
  ...Object.keys(PEOPLE).map((person) => first(person)),
  ...["fresh", "set_up", "invited"].map((person) => first(person, { name: `again ${person}` })),
  ...["ann", "bob", "cat"].map((person) => first(person)),
];
export const tables = [
  ...["bots", "computers", "browser_profiles", "memory_documents", "audit_events"],
  ...chats.tables,
];
export const queries = chats.queries;
export const requests = (world) => [
  ...chats.requests(world),
  world.open("memoryDocument", "content"),
];
