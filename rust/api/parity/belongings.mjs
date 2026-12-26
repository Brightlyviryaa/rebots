/** What a person keeps in a Space, one of each kind, as the domains of departures seed them. */
import { ago } from "./world.mjs";

/** Makes the person an owner of the Space. */
export const owns = (world, space, person) =>
  world.owner.query(`UPDATE "space_members" SET "role" = 'owner' WHERE "id" = $1`, [
    world.id(`${space}-${person}`),
  ]);

/** What `person` has there, about a bot of the Space. */
export async function belongings(world, space, person, bot) {
  const name = (kind) => world.id(`${space}-${person}-${kind}`);
  const own = { spaceId: world.id(space), userId: world.id(person) };
  const botId = world.id(bot);
  const [updatedAt, expiresAt] = [ago(1), ago(-1)];
  await world.insert("secrets", { id: name("secret"), ...own, kind: "x", ciphertext: "x" });
  await world.insert("bot_secrets", {
    ...{ id: name("bot-secret"), ...own, botId, name: "KEY", origin: "https://a.example" },
    ...{ auth: {}, ciphertext: "x", updatedAt },
  });
  for (const spaceId of [own.spaceId, null]) {
    const id = name(spaceId ? "login" : "login-everywhere");
    await world.insert("vault_credentials", {
      ...{ id, userId: own.userId, spaceId, name: spaceId ? "login" : `login-${space}` },
      ...{ origin: "https://a.example", auth: {}, ciphertext: "x", updatedAt },
    });
    await world.insert("vault_credential_bots", {
      ...{ id: `${id}-bot`, credentialId: id, botId, ...own },
    });
  }
  const serverId = name("server");
  await world.insert("mcp_servers", {
    ...{ id: serverId, ...own, slug: "own", name: "Own", transport: "streamable_http", updatedAt },
  });
  await world.insert("bot_mcp_servers", { id: name("uses"), ...own, botId, serverId, updatedAt });
  await world.insert("mcp_oauth_sessions", {
    ...{ id: name("tool-sign-in"), ...own, serverId, endpoint: "https://a.example/mcp" },
    ...{ redirectUri: "https://a.example/back", oauthCiphertext: "x" },
  });
  await world.insert("agent_skills", {
    ...{ id: name("skill"), ...own, name: "own", description: "d", content: "c", updatedAt },
  });
  await world.insert("capability_installs", {
    ...{ id: name("install"), ...own, kind: "plugin", name: "Own", source: "own/own" },
  });
  await world.insert("model_oauth_sessions", {
    ...{ id: name("model-sign-in"), ...own, provider: "openai-codex", scope: "x" },
  });
  await world.insert("connections", {
    ...{ id: name("connection"), ...own, connectorId: "gmail", provider: "composio" },
    ...{ displayName: "Mail", status: "connected", updatedAt },
  });
  await world.insert("messaging_identities", {
    ...{ id: name("address"), address: name("address"), ...own, botId, provider: "linq" },
    updatedAt,
  });
  await world.insert("messaging_link_codes", {
    ...{ id: name("code"), code: name("code"), ...own, botId, expiresAt },
  });
  await world.insert("messaging_installations", {
    ...{ id: name("workspace"), provider: "slack", workspaceId: name("workspace"), ...own, botId },
    ...{ workspaceName: "Work", ciphertext: "x", updatedAt },
  });
  await world.insert("messaging_install_sessions", {
    ...{ id: name("installing"), provider: "slack", ...own, botId, expiresAt },
  });
  await world.insert("action_approval_rules", {
    ...{ id: name("rule"), spaceId: own.spaceId, createdByUserId: own.userId },
    ...{ effect: "allow", matchKind: "tool", matchValue: person },
  });
  await world.insert("action_auto_review_preferences", { id: name("review"), ...own, updatedAt });
  await world.insert("notification_preferences", { id: name("notices"), ...own });
  for (const [kind, extra] of [
    ["open", {}],
    ["used", { acceptedAt: ago(1), acceptedByUserId: own.userId }],
    ["late", { expiresAt: ago(1) }],
  ])
    await world.insert("space_invites", {
      ...{ id: name(`invite-${kind}`), spaceId: own.spaceId, tokenHash: name(`invite-${kind}`) },
      ...{ createdByUserId: own.userId, expiresAt, ...extra },
    });
  await world.insert("space_setting_overrides", { ...own, setting: "models" });
}

/** The tables they are in. */
export const tables = [
  ...["secrets", "bot_secrets", "vault_credentials", "vault_credential_bots", "mcp_servers"],
  ...["bot_mcp_servers", "mcp_oauth_sessions", "agent_skills", "capability_installs"],
  ...["mcp_server_spaces", "agent_skill_spaces", "capability_install_spaces"],
  ...["model_oauth_sessions", "connections", "messaging_identities", "messaging_link_codes"],
  ...["messaging_installations", "messaging_install_sessions", "action_approval_rules"],
  ...["action_auto_review_preferences", "notification_preferences", "space_invites"],
  ...["space_setting_overrides", "space_members", "member", "spaces", "bot_sections"],
];

/** A browser whose sign-ins the bots of the Space use. */
export async function browser(world, space, person, name, extra = {}) {
  const connectionId = world.id(`${space}-${person}-${name}`);
  const spaceId = world.id(space);
  await world.insert("browser_sync_connections", {
    ...{ id: connectionId, spaceId, userId: world.id(person), name, tokenHash: connectionId },
    ...{ updatedAt: ago(1), revision: 3, ...extra },
  });
  for (const site of ["a", "b"])
    await world.insert("browser_sync_sites", {
      ...{ id: `${connectionId}-${site}`, connectionId, spaceId, siteKey: site },
      ...{ origin: `https://${site}.example`, ciphertext: "x", updatedAt: ago(1) },
    });
}

export const queries = {
  browsers: `SELECT to_jsonb(paired) - 'tokenHash' AS row FROM "browser_sync_connections" AS paired WHERE paired."spaceId" LIKE $1`,
  sites: `SELECT to_jsonb(site) AS row FROM "browser_sync_sites" AS site WHERE site."connectionId" LIKE $1`,
};
