/** Tool servers, installs and what limits them, as the domains about integrations seed them. */
import { stored } from "./domains/vault.mjs";
import { ago, DAY, NOW } from "./world.mjs";

const json = (value) => JSON.stringify(value);
export const ofOrganization = (world, organization = "org") => ({
  ...{ spaceId: null, userId: null, organizationId: world.id(organization) },
});

/** Adds what a server keeps to itself: a value is sealed for it, and text is stored as it is. */
export async function secret(world, name, holds, extra = {}) {
  const id = world.id(name);
  await world.insert("secrets", {
    ...{ id, kind: "mcp", userId: world.id("ann"), spaceId: world.id("home") },
    ciphertext: typeof holds === "string" ? holds : stored(json(holds), id),
    ...extra,
  });
  return id;
}

/** Each is newer than the one before. */
function made(world) {
  world.made = (world.made ?? 0) + 1;
  return new Date(NOW - DAY + world.made);
}

/** Adds a server of ann's, unless `extra` says otherwise. `holds` is what its secret does. */
export async function server(world, name, { holds, owner, ...extra } = {}) {
  const secretId =
    holds === undefined ? null : await secret(world, `secret-of-${name}`, holds, owner);
  const lists = Object.entries(extra).map(([column, value]) => [
    column,
    Array.isArray(value) ? json(value) : value,
  ]);
  await world.insert("mcp_servers", {
    id: world.id(name),
    ...{ slug: name.replaceAll(" ", "-"), name, transport: "streamable_http", secretId },
    ...{ spaceId: world.id("home"), userId: world.id("ann") },
    endpoint: `https://${name.replaceAll(" ", "-")}.example/mcp`,
    createdAt: made(world),
    updatedAt: ago(1),
    ...Object.fromEntries(lists),
  });
}

export const install = (world, name, extra = {}) =>
  world.insert("capability_installs", {
    id: world.id(name),
    ...{ kind: "mcp", name, source: `https://${name.replaceAll(" ", "-")}.example/mcp` },
    ...{ spaceId: world.id("home"), userId: world.id("ann") },
    createdAt: made(world),
    ...extra,
  });

export const assign = (world, bot, server, extra = {}) =>
  world.insert("bot_mcp_servers", {
    id: world.id(`${bot}-has-${server}`),
    ...{ botId: world.id(bot), serverId: world.id(server) },
    ...{ spaceId: world.id("home"), userId: world.id("ann") },
    createdAt: made(world),
    updatedAt: ago(1),
    ...extra,
  });

/** Which tools the Space `home` allows its members. */
export const policy = (columns) => async (world) => {
  await world.owner.query(`DELETE FROM "space_policies" WHERE "spaceId" = $1`, [world.id("home")]);
  if (columns)
    await world.insert("space_policies", {
      ...{ spaceId: world.id("home"), updatedAt: ago(1), ...columns(world) },
    });
};
/** Allows only these tools, each a kind and a name. */
export const restricted = (...keys) =>
  policy((world) => ({
    restrictTools: true,
    allowedTools: keys.map(([kind, name]) => `${kind}:${world.id(name)}`),
  }));
/** Whether the organization allows servers, plugins and APIs of members' own. */
export const allows =
  (...columns) =>
  (world) =>
    world.owner.query(
      `UPDATE "organization" SET "allowPersonalMcp" = $2, "allowPersonalPlugins" = $3, "allowCustomApis" = $4 WHERE "id" = $1`,
      [world.id("org"), ...columns],
    );

/** Sets what administrators saved for a provider, which the whole server has one of. Text is stored
 * as it is, and nothing removes it. */
export const configured = (id, config) => async (world) => {
  await world.owner.query(`DELETE FROM "integration_provider_configs" WHERE "id" = $1`, [id]);
  if (config !== undefined)
    await world.insert("integration_provider_configs", {
      ...{ id, updatedAt: ago(1) },
      ciphertext:
        typeof config === "string" ? config : stored(json(config), `integration-provider:${id}`),
    });
};
const CLIENTS = "mcp-oauth-default-clients";
export const clientsRow = (text) => stored(text, `integration-provider:${CLIENTS}`);
/** The same for everyone's clients. */
export const defaultClients = (sealed) => configured(CLIENTS, sealed);
/** Asks in another Space than the one of the session. */
export const within = (space) => (world) => ({ "x-rakazo-space-id": world.id(space) });
