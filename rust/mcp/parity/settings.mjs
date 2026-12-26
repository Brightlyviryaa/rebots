import { workspace } from "../../api/parity/workspace.mjs";
import { differences, each, rust, same, typescript } from "./bench.mjs";
import { random } from "./wrong.mjs";

// Puts together what is stored for a tool server and what a person enters for it, chosen at
// random, and compares what each side stores then and whether it takes the server for a new one.
//
//   node --import tsx rust/mcp/parity/settings.mjs <example mcp_sign_ins> [count] [first]

const [program, count = 20_000, first = 1] = process.argv.slice(2);
const api = (path) => import(new URL(`../../../apps/api/src/${path}`, import.meta.url).href);
const { buildMcpUpdateMaterial, legacyMcpArgs, mcpUpdateMoves } = await api(
  "integrations/mcp-material.ts",
);
const { assertMcpOAuthTemplates } = await api("integrations/mcp-servers.ts");
const { buildMcpCredentialBlob } = await typescript("mcp-server-tool.ts");
const { McpServerConfigInput } = await workspace("@rakazo/contracts");

function pieces(pick) {
  const one = (...list) => list[pick(list.length)];
  const maybe = (value) => (pick(2) ? value : undefined);
  const some = (names, value) =>
    Object.fromEntries(Array.from({ length: pick(3) }, () => [one(...names), value()]));
  const word = () =>
    one(
      "",
      "",
      "plain",
      "other",
      "{{oauth.access_token}}",
      "a {{ oauth.client_id }}{{oauth.wrong}}",
      "{{oauth.nothing}}",
    );
  const env = () => some(["REGION", "TOKEN", "FILE"], word);
  const headers = () => some(["Authorization", "X-Region", "x-key"], word);
  const files = () => some(["FILE", "CREDENTIALS"], word);
  const args = () => Array.from({ length: pick(3) }, () => one("-y", "package", "--token=abc"));
  const servers = [undefined, "https://a.test/", "https://b.test/x", "https://a.test"];
  const material = () => ({
    secret: one(undefined, undefined, "", "secret", "Bearer other"),
    args: maybe(args()),
    env: maybe(env()),
    files: maybe(files()),
    headers: maybe(headers()),
    oauthClient: maybe({
      client_id: one("one", "two"),
      client_secret: one(undefined, "client-secret", "another"),
      scope: one(undefined, "read", "write", ""),
      authorization_params: one(undefined, "prompt=consent"),
      authorization_server: one(...servers),
    }),
    oauth: maybe({ tokens: maybe({ access_token: "access" }) }),
    oauthGeneration: one(undefined, undefined, 1),
    other: one(undefined, undefined, "kept"),
  });
  const client = (local) =>
    one(undefined, undefined, null, {
      clientId: one("one", "two", " one "),
      clientSecret: one(undefined, "client-secret", "another"),
      scope: one(undefined, undefined, "read", ""),
      authorizationParams: one(undefined, undefined, "prompt=consent", ""),
      ...(local && { authorizationServer: one(...servers.slice(1)) }),
    });
  const entered = () => {
    const transport = one("streamable_http", "sse", "stdio", "stdio");
    const local = transport === "stdio";
    return {
      slug: "server",
      name: "Server",
      transport,
      clearCredential: one(undefined, undefined, undefined, true, false),
      secret: one(undefined, undefined, "", "secret", "entered"),
      oauthClient: client(local),
      ...(local
        ? { command: one("npx", "node"), args: args(), env: maybe(env()), files: maybe(files()) }
        : { endpoint: one("https://a.test/mcp", "https://b.test"), headers: maybe(headers()) }),
    };
  };
  // Most servers have few credentials, or none.
  const few = (all) =>
    Object.fromEntries(Object.entries(all).filter(() => one(true, false, false)));
  return { one, args, few, material, entered };
}

const client = rust(program);
const seen = {};
const seeds = Array.from({ length: Number(count) }, (_, index) => Number(first) + index);
await each(seeds, 64, async (seed) => {
  const { one, args, few, material, entered } = pieces(random(seed));
  const plain = (value) => value && JSON.parse(JSON.stringify(value));
  const { slug, name, transport, command, endpoint, ...credentials } = entered();
  const given = one(credentials, few(credentials));
  const asked = plain({ slug, name, transport, command, endpoint, ...given });
  const config = McpServerConfigInput.parse(asked);
  const stored = plain(one(material(), few(material())));
  const moves = one(true, false, false);
  const now = {
    transport: one(config.transport, config.transport, "streamable-http", "stdio"),
    command: one(config.command ?? null, "npx"),
    args: args(),
  };
  if (one(true, false)) now.args = [];
  if (!stored.args) stored.args = legacyMcpArgs(now.args);
  const changesCommand = config.transport === "stdio" && now.command !== config.command;
  const it = { name: `${seed}`, stored, entered: plain(config), moves, now, changesCommand };
  const kept = structuredClone(stored);
  const update = buildMcpUpdateMaterial(kept, config, {
    clearOAuth: moves,
    endpointChanged: moves,
    commandChanged: changesCommand,
  });
  let wrong = null;
  try {
    assertMcpOAuthTemplates(config.env ?? {}, config.files ?? {}, Boolean(config.oauthClient));
  } catch (error) {
    wrong = error.message;
  }
  const fresh = JSON.parse(buildMcpCredentialBlob(config));
  // An empty secret is none, and only TypeScript writes it down.
  if (fresh?.secret === "") delete fresh.secret;
  const ts = {
    update: plain(update),
    moves: mcpUpdateMoves(now, kept, config, update, moves),
    new: fresh,
    wrong,
  };
  same(it.name, "", ts, await client.ask(it));
  const kind = `${update.action} ${ts.moves ? "elsewhere" : "in place"}`;
  seen[kind] = (seen[kind] ?? 0) + 1;
});
await client.end();
console.log(`${count} updates, ${JSON.stringify(seen)}, ${differences.count} different`);
process.exit(differences.count ? 1 : 0);
