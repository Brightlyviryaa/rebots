import { ago } from "../world.mjs";

/** Each new person has done one thing, in a Space of their own that is their organization's first. */
const DONE = {
  nothing: () => {},
  wrote: async (world, own) => {
    await world.bot("wrote-bot", "wrote", own.space);
    await world.thread("wrote-chat", "wrote-bot", { ...own.of });
    await world.insert("messages", {
      id: world.id("wrote-message"),
      threadId: world.id("wrote-chat"),
      seq: 1,
      role: "user",
      blocks: [],
      authorUserId: world.id("wrote"),
    });
  },
  connected: (world, own) => connection(world, "connected", own.of),
  asking: (world, own) => connection(world, "asking", { ...own.of, status: "pending" }),
  shared: (world, own) =>
    connection(world, "shared", { spaceId: null, userId: null, organizationId: own.organization }),
  installed: (world, own) => install(world, "installed", own.of),
  skilled: (world, own) => install(world, "skilled", { ...own.of, kind: "skill" }),
  served: (world, own) => server(world, "served", own.of),
  sick: (world, own) => server(world, "sick", { ...own.of, healthStatus: "error" }),
  served_wide: (world, own) =>
    server(world, "served_wide", { organizationId: own.organization, organizationWide: true }),
  served_none: (world, own) =>
    server(world, "served_none", { organizationId: own.organization, organizationWide: false }),
  routine: async (world, own) => {
    await world.bot("routine-bot", "routine", own.space);
    await world.insert("routines", {
      id: world.id("routine-routine"),
      ...own.of,
      botId: world.id("routine-bot"),
      name: "r",
      prompt: "p",
      crons: [],
      updatedAt: new Date(),
    });
  },
  two: async (world, own) => {
    await world.bot("two-a", "two", own.space, { archivedAt: new Date() });
    await world.bot("two-b", "two", own.space);
  },
  messaging: async (world, own) => {
    await world.bot("messaging-bot", "messaging", own.space);
    await world.insert("messaging_installations", {
      id: world.id("messaging-install"),
      ...own.of,
      provider: "slack",
      workspaceId: world.id("messaging"),
      workspaceName: "w",
      botId: world.id("messaging-bot"),
      ciphertext: "x",
      updatedAt: new Date(),
    });
  },
};
const connection = (world, name, extra) =>
  world.insert("connections", {
    id: world.id(`${name}-connection`),
    connectorId: "c",
    provider: "p",
    displayName: "d",
    status: "connected",
    updatedAt: new Date(),
    ...extra,
  });
const install = (world, name, extra) =>
  world.insert("capability_installs", {
    id: world.id(`${name}-install`),
    kind: "api",
    name: "n",
    source: "s",
    ...extra,
  });
const server = (world, name, extra) =>
  world.insert("mcp_servers", {
    id: world.id(`${name}-server`),
    slug: name.replaceAll("_", "-"),
    name,
    transport: "http",
    healthStatus: "ok",
    updatedAt: new Date(),
    ...extra,
  });

export async function seed(world) {
  await world.owner.query(`UPDATE "spaces" SET "createdByUserId" = $1 WHERE "id" = $2`, [
    world.id("ann"),
    world.id("home"),
  ]);
  await world.owner.query(`UPDATE "user" SET "createdAt" = $1 WHERE "id" = $2`, [
    ago(31),
    world.id("ann"),
  ]);
  for (const [name, done] of Object.entries(DONE)) {
    await world.person(name);
    const organization = `${name}-org`;
    await world.organization(organization, { [name]: "owner" });
    const extra = { isDefault: true, createdByUserId: world.id(name) };
    await world.space(`${name}-space`, organization, [name], extra);
    await world.session(name, name, organization);
    await done(world, {
      space: `${name}-space`,
      organization: world.id(organization),
      of: { spaceId: world.id(`${name}-space`), userId: world.id(name) },
    });
  }
}

const survey = (as, input) => ({
  call: "onboarding/signupSurvey",
  as,
  name: `signupSurvey ${as} ${JSON.stringify(input)}`,
  input,
});

export const steps = [
  ...["ann", "bob", "cat", ...Object.keys(DONE)].map((as) => ({
    call: "onboarding/checklist",
    as,
    name: `checklist ${as}`,
  })),
  survey("ann", {}),
  survey("bob", { reason: " To try ", use: "work", teamSize: "2-10", source: "A friend\u0000" }),
  survey("bob", { reason: " To try ", use: "work", teamSize: "2-10", source: "A friend" }),
  survey("cat", { reason: " ", use: "personal", teamSize: "2-10" }),
  survey("ann", { use: "both", teamSize: "201+", more: 1 }),
  survey("ann", { use: "play" }),
];

export const tables = ["signup_surveys"];
