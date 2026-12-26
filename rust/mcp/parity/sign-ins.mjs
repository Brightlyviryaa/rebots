import { createHash } from "node:crypto";
import { setTimeout as sleep } from "node:timers/promises";
import { certificate } from "../../api/parity/certificates.mjs";
import { plainlyAsked, withoutStream } from "./asked.mjs";
import {
  differences,
  differing,
  each,
  folder,
  logs,
  NEAR,
  report,
  runWithLogContext,
  rust,
  sorted,
  typescript,
} from "./bench.mjs";
import { listen } from "./server.mjs";
import { scenarios as told, answers as usualAnswers } from "./sign-in-scenarios.mjs";
import { toldByNode, toldByRust } from "./told.mjs";
import { wrongSignIns } from "./wrong-sign-ins.mjs";

// Signs in to the same tool servers, good and bad, with the Rust client and with TypeScript's,
// and compares what comes of it: where people are sent, what is kept, what is said when it goes
// wrong, what the servers were asked and what was logged.
//
//   node --import tsx rust/mcp/parity/sign-ins.mjs <example mcp_sign_ins> [scenario…]
//
// `WRONG=<count> SEED=<first>` signs in to that many servers whose answers are wrong at random
// instead, and `SHOW=1` prints each outcome.

const [program, ...only] = process.argv.slice(2);
const { SHOW, WRONG, SEED = 1 } = process.env;
const near = certificate(folder, [`IP:${NEAR}`]);

const { StoredMcpOAuthProvider, McpCredentialRefusedError, requestRefresh } = await typescript(
  "oauth/mcp-oauth-provider.ts",
);
const network = await typescript("oauth/mcp-oauth-network.ts");
const clients = await typescript("oauth/mcp-oauth-default-clients.ts");
const dcr = await typescript("oauth/mcp-oauth-dcr.ts");
const { needsMcpOAuthClient } = await typescript("mcp-server-health.ts");
const failures = await typescript("mcp-server-health.ts");
const { mcpBearerHeader } = await typescript("oauth/mcp-oauth-secrets.ts");
const { McpSession } = await typescript("mcp-transport.ts");
const { StreamableHTTPClientTransport } = await import(
  new URL(
    "../../../packages/adapters/node_modules/@modelcontextprotocol/sdk/dist/esm/client/streamableHttp.js",
    import.meta.url,
  ).href
);
const { InvalidGrantError } = await import(
  new URL(
    "../../../packages/adapters/node_modules/@modelcontextprotocol/sdk/dist/esm/server/auth/errors.js",
    import.meta.url,
  ).href
);

const shown = (error) => ({ error: toldByNode(error) });

/** What TypeScript makes of a case, step by step. */
async function ask(it) {
  const { endpoint, issuer, redirect } = it;
  const allowPrivateEndpoint = it.allowPrivate !== false;
  const defaults = clients.parseMcpOAuthDefaultClients(JSON.stringify(it.defaults), "defaults");
  const source = clients.fixedMcpOAuthDefaultClients(defaults);
  const material = structuredClone(it.material);
  const dropped =
    it.drops === true && redirect && dcr.dropIncompatibleDcrClient(material, redirect);
  let stored = structuredClone(it.stored ?? it.material);
  const kept = [];
  const answers = [...(it.answers ?? [])];
  let leadsTo;
  const target = endpoint ?? issuer;
  const persist = async (next, seen) => {
    kept.push({ material: structuredClone(next), seen: seen === undefined ? [] : [seen] });
    const answer = answers.shift();
    if (answer === "refuse") throw new McpCredentialRefusedError("no longer");
    if (answer === "fail") throw new Error("disk full");
    stored = structuredClone(next);
    return answer ?? undefined;
  };
  const refresh = async (held) => {
    const own = network.oauthFetch(target, {}, {}, allowPrivateEndpoint, source.secrets());
    const at = [allowPrivateEndpoint, defaults, endpoint ?? null, true];
    try {
      const tokens = await requestRefresh(structuredClone(stored), held, own.fetch, ...at);
      return { tokens, obtainedAt: Date.now() };
    } catch (error) {
      if (error instanceof InvalidGrantError) return {};
      throw error;
    } finally {
      await own.close();
    }
  };
  const provider = new StoredMcpOAuthProvider("server", material, persist, {
    allowPrivateEndpoint,
    mcpEndpoint: endpoint,
    defaultClients: defaults,
    redirectUri: redirect,
    state: it.state,
    additionalAccount: it.anotherAccount === true,
    deferPersist: dropped ? "all" : it.defer,
    ...(it.renews !== false && { refresh }),
    ...(it.asksPerson && {
      onAuthorization: (url) => {
        leadsTo = url;
      },
    }),
  });
  const signIn = async (step) => {
    const { code } = step;
    const begins = code === undefined;
    const given = endpoint ? material : network.withoutRequestCredentials(material);
    const own = network.oauthFetch(
      target,
      {},
      begins ? given : { oauth: { clientInformation: material.oauth?.clientInformation } },
      allowPrivateEndpoint,
      source.secrets(),
      begins && it.fallsBack === false,
    );
    if (step.stored) {
      provider.adoptClientBinding(step.stored.oauthClient);
      provider.prepareForCompletion(
        dcr.shouldDeferPreGrantOnComplete(step.stored, provider.sessionClientInformation),
      );
    }
    try {
      if (step.do === "begin") {
        const url = new URL(target);
        await network.startRemoteAuthorization(provider, url, own, () => leadsTo !== undefined);
      } else if (step.do === "finish") {
        const to = { authProvider: provider, fetch: own.fetch };
        await new StreamableHTTPClientTransport(new URL(target), to).finishAuth(code);
      } else {
        const fetchFn = begins ? provider.wrapFetch(own.fetch) : own.fetch;
        await network.authorizeAtIssuer(provider, new URL(target).href, fetchFn, code);
      }
      return "done";
    } catch (error) {
      if (leadsTo && begins) return "sent";
      return {
        said: toldByNode(error),
        public: toldByNode(own.publicError(error, "Could not sign in")),
        needsClient: needsMcpOAuthClient(error),
        refusedRedirect: own.refusedRedirect(),
        refusedRegistration: failures.refusedRegistration(
          own.failedRequest(),
          provider.discoveryState(),
        ),
      };
    } finally {
      await own.close();
    }
  };
  const token = async () => (await provider.tokens())?.access_token ?? null;
  const session = async () => {
    const one = new McpSession();
    const { protocol } = new URL(endpoint);
    const { secret, headers } = material;
    try {
      await one.connectRemote({
        url: endpoint,
        urlPolicy: {
          allowHttpLocalhost: protocol === "http:",
          allowLocalHttpCredentials: protocol === "http:",
          allowPrivateEndpoint,
        },
        transport: it.transport ?? "streamable-http",
        allowLegacySse: it.transport === "sse",
        headerPolicy: {
          headers: { ...headers, ...(secret && { Authorization: mcpBearerHeader(secret) }) },
        },
        authProvider: provider,
        fallbackToSse: false,
        timeoutMs: 5_000,
      });
      const { tools } = await one.listTools();
      await sleep(300);
      return tools.map(({ name }) => name);
    } finally {
      await one.close();
    }
  };
  const does = {
    token,
    session,
    twice: () => Promise.all([token(), token()]),
    refused: async () => {
      await provider.replaceRejectedToken();
      return "done";
    },
    needs: () =>
      network.inspectOAuthRequirements(source, {}, allowPrivateEndpoint, endpoint, undefined),
  };
  const steps = [];
  for (const step of it.steps) {
    // What a step does is as if the server had taken a while.
    steps.push(await (does[step.do]?.() ?? signIn(step)).catch(shown));
  }
  const usesDefault = provider.usesDefaultClient();
  return { steps, kept, leadsTo: leadsTo?.href ?? null, held: material, usesDefault };
}

/** Leaves out what each says in its own words: the parts of a wrong answer, where JSON goes wrong,
 * and an address with a password, which Rust does not repeat. */
const inShort = (text) =>
  text
    .replace(
      /(?<=: |^)(?:ZodError: )?(?:\[\n {2}\{[\s\S]*?\n\]|Invalid answer at [\s\S]*?(?=\. Raw|$))/,
      "wrong",
    )
    .replace(
      /(?<=: |^)(?:Expected|Unexpected|Unterminated|Bad|No number)[\s\S]*? JSON[\s\S]*?(?=\. Raw|$)/,
      "wrong",
    );

/** The same words for what is by chance: ports, times, secrets of one sign-in. */
function plainly(value, ports, verifiers) {
  let text = JSON.stringify(value ?? null);
  for (const [name, port] of Object.entries(ports)) {
    text = text.replaceAll(new RegExp(`(?::|%3A)${port}\\b`, "g"), `:<${name}>`);
  }
  for (const verifier of verifiers) {
    const challenge = createHash("sha256").update(verifier).digest("base64url");
    text = text.replaceAll(challenge, "<challenge>").replaceAll(verifier, "<verifier>");
    text = text.replaceAll(verifier.replaceAll("~", "%7E"), "<verifier>");
  }
  const now = Date.now();
  text = text.replace(/\b1[789]\d{11}\b/g, (at) => (Math.abs(at - now) < 60_000 ? "0" : at));
  return JSON.parse(text, (_key, value) => (typeof value === "string" ? inShort(value) : value));
}
const verifiersIn = (value) =>
  [...JSON.stringify(value).matchAll(/"(?:codeVerifier":"|[^"]*code_verifier=)([\w.~-]{43})/g)].map(
    ([, one]) => one,
  );

// The library tells its users where TypeScript's own logs do not go.
console.warn = () => {};

const scenarios = WRONG ? wrongSignIns(Number(WRONG), Number(SEED)) : told;
const chosen = Object.entries(scenarios).filter(([name]) => !only.length || only.includes(name));

/** Starts the two servers of a scenario for one side, and says what is to be done with them. */
async function serve(name, scenario, side) {
  const asked = [];
  const state = { count: {}, streams: [], codes: {} };
  const at = {};
  const servers = {};
  for (const role of ["tool", "auth"]) {
    const isLocal = role === "tool" && scenario.local;
    const host = isLocal ? "127.0.0.1" : NEAR;
    const handle = async (one, response) => {
      const url = new URL(one.url, "http://x");
      const { headers, ...record } = one.record;
      // Node names itself otherwise to its own machine.
      if (headers["user-agent"] === "node") headers["user-agent"] = "undici";
      asked.push({ to: role, path: one.url, headers, ...record });
      const answer = await (scenario[role] ?? usualAnswers[role])(
        { ...one, path: url.pathname, query: url.searchParams },
        { ...state, at, scenario, side, more: (text) => response.write(text) },
      );
      if (answer?.open) state.streams.push(response);
      return answer;
    };
    servers[role] = await listen(handle, host, isLocal ? undefined : near);
    at[role] = `${isLocal ? "http" : "https"}://${host}:${servers[role].port}`;
  }
  const ports = { tool: servers.tool.port, auth: servers.auth.port };
  const of = (value) => (typeof value === "function" ? value(at) : value);
  // What the servers do is not for the clients to know.
  const theirs = [
    "tool",
    "auth",
    "resource",
    "metadata",
    "client",
    "grant",
    "challenge",
    "accepts",
  ];
  const own = Object.entries(scenario).filter(([key]) => !theirs.includes(key));
  const it = Object.fromEntries(own.map(([key, value]) => [key, of(value)]));
  it.name = name;
  it.endpoint = it.endpoint === undefined ? `${at.tool}/mcp` : it.endpoint;
  it.material ??= {};
  it.defaults ??= {};
  it.steps ??= [{ do: "begin" }];
  if (it.redirect === undefined) it.redirect = "https://app.example/callback";
  if (it.redirect === null) delete it.redirect;
  it.state ??= "state-1";
  it.asksPerson ??= true;
  const close = () => {
    for (const server of Object.values(servers)) {
      server.close();
      server.server.close();
    }
  };
  return { it, ports, asked, close };
}

const client = rust(program);
const seen = {};
async function compare(name, scenario) {
  logs.ts.delete(name);
  logs.rust.delete(name);
  const [ts, other] = [await serve(name, scenario, "ts"), await serve(name, scenario, "rust")];
  const context = { scenario: name, "user.id": "u" };
  const [answer, answered] = await Promise.all([
    runWithLogContext(context, () => ask(ts.it)).catch(shown),
    client.ask(other.it),
  ]);
  ts.close();
  other.close();
  const read = (side, value) => {
    const all = [value, side.asked];
    return plainly(value, side.ports, verifiersIn(all));
  };
  const steps = (answered.steps ?? []).map((step) => {
    if (step?.error) return { error: toldByRust(step.error) };
    if (step?.said)
      return { ...step, said: toldByRust(step.said), public: toldByRust(step.public) };
    return step;
  });
  const one = read(ts, { ...answer, asked: ts.asked, log: logs.ts.get(name) });
  const two = read(other, { ...answered, steps, asked: other.asked, log: logs.rust.get(name) });
  const keys = ["steps", "kept", "leadsTo", "held", "usesDefault"];
  const found = keys.flatMap((key) => differing(name, key, one[key], two[key]));
  const listens = ({ method, path }) => method === "GET" && path === "/mcp";
  const isUsed = ts.it.steps.some((step) => step.do === "session");
  const asked = (list) => plainlyAsked(list).filter((it) => isUsed || !listens(it));
  const byNode = withoutStream(asked(one.asked));
  found.push(...differing(name, "asked", sorted(byNode), sorted(asked(two.asked))));
  found.push(...differing(name, "log", sorted(one.log), sorted(two.log)));
  if (SHOW) console.log(name, "→", JSON.stringify(SHOW === "1" ? one.steps : one));
  return { found, last: one.steps?.at(-1) };
}

await each(chosen, WRONG ? 16 : 24, async ([name, scenario]) => {
  let { found, last } = await compare(name, scenario);
  // Of two requests that are refused at the same moment, either may be the first to renew.
  for (let left = WRONG ? 5 : 0; left > 0 && found.length > 0; left -= 1)
    ({ found, last } = await compare(name, scenario));
  report(found);
  const kind = typeof last === "string" ? last : last?.said || last?.error ? "failed" : "answered";
  seen[kind] = (seen[kind] ?? 0) + 1;
});
await client.end();
console.log(`${chosen.length} sign-ins, ${JSON.stringify(seen)}, ${differences.count} different`);
process.exit(differences.count ? 1 : 0);
