import { workspace } from "../../api/parity/workspace.mjs";
import { differences, each, rust, same, typescript } from "./bench.mjs";
import { toldByNode, toldByRust } from "./told.mjs";
import { random } from "./wrong.mjs";

// Puts together what is stored for a tool server and what a sign-in wants to store, chosen at
// random, and compares what each side keeps and which of it both call secret.
//
//   node --import tsx rust/mcp/parity/materials.mjs <example mcp_sign_ins> [count] [first]

const [program, count = 20_000, first = 1] = process.argv.slice(2);
const { McpOAuthBroker } = await typescript("oauth/mcp-oauth.ts");
const { oauthMaterialSecrets } = await typescript("oauth/mcp-oauth-secrets.ts");
const { mcpOAuthEnvReferences } = await workspace("@rakazo/contracts");
const { shouldDeferPreGrantOnComplete } = await typescript("oauth/mcp-oauth-dcr.ts");

function pieces(pick) {
  const one = (...list) => list[pick(list.length)];
  const maybe = (value) => (pick(2) ? value : undefined);
  const tokens = () => ({
    access_token: one("access-one", "access-two", "short", " spaced access ", ""),
    refresh_token: one(undefined, "renewing-one", "renewing-two", ""),
    token_type: one("Bearer", "bearer"),
    expires_in: one(undefined, 3600, 0, "3600"),
    issuer: maybe("https://a.test"),
  });
  const oauth = () => ({
    tokens: maybe(tokens()),
    obtainedAt: one(undefined, 0, 1_700_000_000_000),
    codeVerifier: maybe("verifier"),
    clientInformation: maybe({
      client_id: one("registered-one", "registered-two"),
      client_secret: maybe(one("secret-of-client", "s", 5)),
      redirect_uris: maybe(["https://app.example/callback"]),
    }),
    discoveryState: maybe({ authorizationServerUrl: one("https://a.test", "https://b.test/") }),
  });
  const client = () => ({
    client_id: one("own-one", "own-two"),
    client_secret: one(undefined, "own-secret-value", "own-other-secret", ""),
    authorization_server: one(undefined, "https://a.test", "https://a.test/", "https://b.test"),
    scope: maybe(one("read", "")),
    authorization_params: maybe(one("prompt=consent", "a=1", "")),
    more: maybe(1),
  });
  const words = [
    "plain",
    "12345678",
    "sk-abcdefghijklmnopqrstuvwxyz0123456789",
    "Bearer abcdefghijklmnop1234",
    "basic dXNlcjpwYXNzd29yZA==",
    " Bearer  spaced-token-1234 ",
    "{{oauth.access_token}}",
    "a {{ oauth.refresh_token }} b {{oauth.nothing}} {{oauth.access_token}}",
    "{{OAUTH.access_token}}{{other}}",
    '{"type":"service_account","private_key":"-----BEGIN PRIVATE KEY-----\\nabc"}',
    "https://user:password@a.test/x",
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl",
    "",
    "true",
    "deadbeefdeadbeefdeadbeefdeadbeef",
    "/usr/local/bin/thing",
    "2026-01-01",
  ];
  const word = () => words[pick(words.length)];
  const names = [
    "Authorization",
    "X-Api-Key",
    "x_key",
    "Region",
    "GITHUB_TOKEN",
    "PASSWORD",
    "PORT",
    "client-secret",
    "Cookie",
    "monkey",
    "DATABASE_URL",
  ];
  const map = () =>
    Object.fromEntries(Array.from({ length: pick(4) }, () => [one(...names), word()]));
  const material = () => ({
    secret: maybe(word()),
    env: maybe(map()),
    headers: maybe(map()),
    files: maybe({ "a.json": word() }),
    oauthClient: maybe(client()),
    oauth: maybe(oauth()),
    oauthGeneration: one(undefined, undefined, 0, 1, 2),
    other: maybe("kept"),
  });
  return { one, word, material, tokens };
}

/** What is stored after TypeScript wanted to store something over it. */
async function merged(it) {
  let material;
  let kept;
  const server = { endpoint: null, secretId: "secret", spaceId: "s", organizationId: null };
  const answers = {
    "mcpServer.findFirst": () => server,
    "secret.findFirst": () => ({ id: "secret", ciphertext: "stored" }),
    "mcpServer.update": () => ({ revision: 1 }),
    $transaction: (work) => work(database),
  };
  const model = (path) =>
    new Proxy(async () => null, {
      get: (_, key) => (key === "then" ? undefined : model(path ? `${path}.${key}` : key)),
      apply: async (_, _this, given) => (await answers[path]?.(...given)) ?? null,
    });
  const database = model("");
  const secrets = {
    load: async () => JSON.stringify(it.stored),
    put: async (text) => {
      material = JSON.parse(text);
      return { id: "next", ciphertext: "next" };
    },
    isRemote: () => false,
    remove: async () => {},
  };
  const broker = new McpOAuthBroker(database, secrets);
  const options = {
    ...(it.seen && { storedGrantKey: it.seen[0] }),
    replaceCleared: it.overNone,
    raiseGeneration: it.endsOthers,
    onKept: (grant) => {
      kept = structuredClone(grant);
    },
  };
  const context = { spaceId: "s", userId: "u" };
  try {
    await broker.replaceMaterial("server", structuredClone(it.new), context, options);
  } catch (error) {
    return { error: toldByNode(error) };
  }
  return { stored: Boolean(material), material, kept };
}

const client = rust(program);
const seen = {};
const seeds = Array.from({ length: Number(count) }, (_, index) => Number(first) + index);
await each(seeds, 64, async (seed) => {
  const pick = random(seed);
  const { one, word, material, tokens } = pieces(pick);
  const plain = (value) => JSON.parse(JSON.stringify(value));
  const stored = plain(material());
  // Mostly what an earlier look at the same server gave.
  const next = plain(
    pick(3) ? { ...structuredClone(stored), oauth: material().oauth } : material(),
  );
  const keyOf = (held) =>
    held && JSON.stringify([held.refresh_token ?? null, held.access_token ?? null]);
  const seenKey = one(keyOf(stored.oauth?.tokens), keyOf(tokens()), undefined);
  const it = {
    name: `${seed}`,
    stored,
    new: next,
    ...(pick(3) && { seen: [seenKey ?? null] }),
    overNone: pick(2) === 1,
    endsOthers: pick(4) === 0,
    text: `${word()} ${word()}`,
  };
  const answered = await client.ask(it);
  const { fields, unknown } = mcpOAuthEnvReferences(it.text);
  const ts = {
    secrets: oauthMaterialSecrets(stored),
    references: { fields, unknown },
    waits: shouldDeferPreGrantOnComplete(stored, next.oauth?.clientInformation),
    merged: await merged(it),
  };
  const other = answered.merged ?? {};
  if (other.error) other.error = toldByRust(other.error);
  // Nothing is written where nothing is left to keep.
  if (!other.stored) delete other.material;
  if (!other.kept) delete other.kept;
  const { kept } = ts.merged;
  if (kept) ts.merged.kept = { tokens: kept.tokens ?? null, obtainedAt: kept.obtainedAt ?? null };
  same(it.name, "", ts, answered);
  const kind = other.error ? "refused" : other.kept ? "kept" : other.stored ? "stored" : "nothing";
  seen[kind] = (seen[kind] ?? 0) + 1;
});
await client.end();
console.log(`${count} materials, ${JSON.stringify(seen)}, ${differences.count} different`);
process.exit(differences.count ? 1 : 0);
