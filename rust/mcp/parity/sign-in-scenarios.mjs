import { event, events, json, text, usual } from "./server.mjs";

// Servers that want a sign-in. Each has two parts: the tool server and the one that signs people
// in. A scenario says what is other than usual.

const RESOURCE = "/.well-known/oauth-protected-resource";
const SERVER = "/.well-known/oauth-authorization-server";
const OPENID = "/.well-known/openid-configuration";

const over = (usually, other, about) => {
  const own = typeof other === "function" ? other({ ...about, usually }) : other;
  if (own?.status || own === "open") return own;
  const merged = { ...usually, ...own };
  for (const [name, value] of Object.entries(merged)) if (value === undefined) delete merged[name];
  return json(merged);
};
const form = (asked) => Object.fromEntries(new URLSearchParams(asked.body));

const usually = usual();
/** A server that keeps a session, so that both libraries ask it for a stream too. */
const works = (asked, ...more) => {
  const answer = usually(asked, ...more);
  if (asked.message?.method !== "initialize") return answer;
  return { ...answer, headers: { ...answer.headers, "mcp-session-id": "s-1" } };
};
export const answers = {
  tool: (asked, about) => {
    const { at, scenario, state } = { ...about, state: about };
    if (asked.path.startsWith(RESOURCE)) {
      const isOwn = asked.path === `${RESOURCE}/mcp`;
      if (!isOwn && !scenario.anyPage) return text(404);
      const page = {
        resource: `${at.tool}/mcp`,
        authorization_servers: [at.auth],
        scopes_supported: ["read", "write"],
      };
      return over(page, scenario.resource, { ...about, asked });
    }
    if (asked.path.startsWith("/.well-known/")) return text(404);
    const token = asked.headers.authorization ?? "";
    const isGood = scenario.accepts ? scenario.accepts(token, asked, about) : /good/.test(token);
    if (!isGood) {
      const asks = scenario.challenge
        ? scenario.challenge(about, asked)
        : `Bearer resource_metadata="${at.tool}${RESOURCE}/mcp"`;
      return text(401, "", asks === null ? {} : { "www-authenticate": asks });
    }
    return works({ ...asked, path: "" }, state, about.more);
  },
  auth: (asked, about) => {
    const { at, scenario, count } = about;
    const { path, method } = asked;
    count[path] = (count[path] ?? 0) + 1;
    const told = { ...about, asked, form: form(asked), nth: count[path] };
    if (path === SERVER || path === OPENID) {
      if (path === (scenario.openid ? SERVER : OPENID)) return text(404);
      const page = {
        issuer: at.auth,
        authorization_endpoint: `${at.auth}/authorize`,
        token_endpoint: `${at.auth}/token`,
        registration_endpoint: `${at.auth}/register`,
        response_types_supported: ["code"],
        grant_types_supported: ["authorization_code", "refresh_token"],
        code_challenge_methods_supported: ["S256"],
        token_endpoint_auth_methods_supported: ["none", "client_secret_post"],
      };
      return over(page, scenario.metadata, told);
    }
    if (path === "/register" && method === "POST") {
      const client = { ...asked.message, client_id: `client-${count[path]}` };
      return over(client, scenario.client, told);
    }
    if (path === "/token" && method === "POST") {
      const grant = {
        access_token: `good-token-${count[path]}`,
        token_type: "Bearer",
        expires_in: 3600,
        refresh_token: `renewing-token-${count[path]}`,
        scope: "read write",
      };
      return over(grant, scenario.grant, told);
    }
    return text(404);
  },
};

const begin = { do: "begin" };
const finish = { do: "finish", code: "code-1" };
const both = [begin, finish];
const token = { do: "token" };
const session = { do: "session" };
const NOW = Date.now();
const minutes = (count) => NOW + count * 60_000;
const found = (at, more) => ({
  authorizationServerUrl: at.auth,
  authorizationServerMetadata: {
    issuer: at.auth,
    authorization_endpoint: `${at.auth}/authorize`,
    token_endpoint: `${at.auth}/token`,
    registration_endpoint: `${at.auth}/register`,
    response_types_supported: ["code"],
    ...more,
  },
  resourceMetadata: { resource: `${at.tool}/mcp`, authorization_servers: [at.auth] },
});
/** Someone who signed in before. */
export const signedIn =
  (own = {}, tokens = {}, metadata = {}) =>
  (at) => ({
    oauth: {
      tokens: {
        access_token: "good-old-token",
        token_type: "Bearer",
        expires_in: 3600,
        refresh_token: "renewing-old-token",
        ...tokens,
      },
      obtainedAt: minutes(-1),
      clientInformation: {
        client_id: "client-old",
        redirect_uris: ["https://app.example/callback"],
      },
      discoveryState: found(at, metadata),
      redirectUri: "https://app.example/callback",
      ...own,
    },
  });
const lapsed = { obtainedAt: minutes(-120) };
const refuses = (error, description, status = 400) =>
  json({ error, ...(description && { error_description: description }) }, {}, status);
export const client = (more) => ({ oauthClient: { client_id: "own-client", ...more } });
export const defaults = (more) => (at) => ({
  [`${at.auth}/`]: {
    client_id: "default-client",
    client_secret: "default-secret",
    servers: [at.tool],
    ...more,
  },
});
const google = (more) => (at) => ({
  oauthClient: { client_id: "own-client", client_secret: "own-client-secret" },
  oauth: {
    discoveryState: {
      ...found(at, { scopes_supported: ["openid", "offline_access"] }),
      authorizationServerUrl: "https://accounts.google.com",
    },
  },
  ...more,
});

export const scenarios = {
  // Beginning.
  usual: { steps: both },
  "no-page-named": { challenge: () => "Bearer", steps: both },
  "no-challenge": { challenge: () => null, steps: both },
  "scope-asked": {
    challenge: ({ at }) =>
      `Bearer resource_metadata="${at.tool}${RESOURCE}/mcp", scope="read admin", error="invalid_token"`,
    steps: both,
  },
  "page-elsewhere": {
    challenge: ({ at }) => `Bearer resource_metadata="${at.tool}/.well-known/other"`,
  },
  "bad-page-address": { challenge: () => 'Bearer resource_metadata="not an address"' },
  "no-page-at-all": { resource: text(404), challenge: () => "Bearer" },
  "page-fails": { resource: text(500, "broken") },
  "page-is-no-json": { resource: text(200, "<html>", { "content-type": "text/html" }) },
  "page-is-wrong": { resource: { resource: 5 } },
  "page-without-servers": { resource: { authorization_servers: undefined } },
  "page-with-no-servers": { resource: { authorization_servers: [] } },
  "page-with-bad-server": { resource: { authorization_servers: ["not an address"] } },
  "page-with-script": { resource: { authorization_servers: ["javascript:alert(1)"] } },
  "page-with-plain-server": { resource: { authorization_servers: ["http://a.test"] } },
  "page-with-metadata-host": {
    resource: { authorization_servers: ["https://169.254.169.254/"] },
  },
  "page-moved": { resource: () => text(302, "", { location: "/other" }) },
  "resource-other-host": { resource: { resource: "https://other.example/mcp" }, steps: both },
  "resource-plain": { resource: { resource: "http://other.example/mcp" }, steps: both },
  "resource-with-fragment": { resource: { resource: "https://other.example/#x" }, steps: both },
  "no-scopes": { resource: { scopes_supported: undefined }, steps: both },
  "empty-scopes": { resource: { scopes_supported: [] } },
  "openid-only": { openid: true, steps: both },
  "openid-whole": {
    openid: true,
    metadata: {
      jwks_uri: "https://a.test/jwks",
      subject_types_supported: ["public"],
      id_token_signing_alg_values_supported: ["RS256"],
    },
    steps: both,
  },
  "server-in-folder": {
    resource: ({ at }) => ({ authorization_servers: [`${at.auth}/tenant`] }),
    metadata: ({ at }) => ({ issuer: `${at.auth}/tenant` }),
    steps: both,
  },
  "server-with-slash": { resource: ({ at }) => ({ authorization_servers: [`${at.auth}/`] }) },
  "no-metadata": { metadata: text(404), steps: both },
  "metadata-fails": { metadata: text(503, "later"), steps: both },
  "metadata-is-wrong": { metadata: { response_types_supported: "code" }, steps: both },
  "metadata-is-no-json": { metadata: text(200, "nothing") },
  "metadata-with-script": { metadata: { authorization_endpoint: "javascript:alert(1)" } },
  "metadata-with-plain-way": { metadata: { authorization_endpoint: "http://a.test/x" } },
  "metadata-other-issuer": { metadata: { issuer: "https://other.example" }, steps: both },
  "way-with-query": {
    metadata: ({ at }) => ({ authorization_endpoint: `${at.auth}/a?x=1&state=mine&y=a+b%20c` }),
  },
  "way-with-credentials": {
    metadata: { authorization_endpoint: "https://a:b@a.test/authorize" },
  },
  "way-with-fragment": { metadata: { authorization_endpoint: "https://a.test/authorize#x" } },
  "way-too-long": {
    metadata: { authorization_endpoint: `https://a.test/authorize?x=${"y".repeat(8_200)}` },
  },
  "way-long": {
    metadata: { authorization_endpoint: `https://a.test/authorize?x=${"y".repeat(7_000)}` },
  },
  "no-code": { metadata: { response_types_supported: ["token"] } },
  "no-challenge-method": { metadata: { code_challenge_methods_supported: ["plain"] } },
  "no-challenge-methods": { metadata: { code_challenge_methods_supported: undefined } },
  "empty-challenge-methods": { metadata: { code_challenge_methods_supported: [] } },
  "offline-scope": {
    metadata: { scopes_supported: ["openid", "offline_access"] },
    steps: both,
  },
  "offline-scope-asked": {
    resource: { scopes_supported: ["read", "offline_access"] },
    metadata: { scopes_supported: ["offline_access"] },
  },
  "offline-without-scopes": {
    resource: { scopes_supported: undefined },
    metadata: { scopes_supported: ["offline_access"] },
  },
  "scopes-with-space": {
    resource: { scopes_supported: [" read ", "", "write"] },
    metadata: { scopes_supported: ["offline_access"] },
  },

  // Registering.
  "no-registration": { metadata: { registration_endpoint: undefined } },
  "registration-refused": { client: text(403, "no") },
  "registration-wants-sign-in": { client: refuses("invalid_token", "Who are you?", 401) },
  "registration-refuses-redirect": {
    client: refuses("invalid_redirect_uri", "Only loopback addresses"),
  },
  "registration-not-for-us": {
    client: refuses(
      "invalid_client_metadata",
      " Dynamic client registration is not available for this client. ",
    ),
  },
  "registration-refuses-metadata": {
    client: refuses("invalid_client_metadata", "Bad grant types"),
  },
  "registration-unknown-code": { client: refuses("very_odd", "Odd\nthings   happen") },
  "registration-hides-secret": {
    material: { secret: "sesame-street", headers: { "x-key": "k1-value" } },
    accepts: () => false,
    client: refuses("invalid_client_metadata", "Bearer sesame-street and k1-value are not known"),
  },
  "registration-fails": { client: text(500, "<html>broken</html>") },
  "registration-is-wrong": { client: { client_id: 5 } },
  "registration-is-no-json": { client: text(201, "fine") },
  "registration-is-long": { client: refuses("x".repeat(65), "y".repeat(9_000)) },
  "registration-long-words": { client: refuses("invalid_request", `${"y".repeat(400)} z`) },
  "registration-cut": { client: () => undefined },
  "registration-with-secret": {
    client: { client_secret: "registered-secret", client_secret_expires_at: 0 },
    steps: both,
  },
  "registration-with-basic": {
    metadata: { token_endpoint_auth_methods_supported: ["client_secret_basic"] },
    client: { client_secret: "registered secret/+", token_endpoint_auth_method: undefined },
    steps: both,
  },
  "registration-names-basic": {
    client: {
      client_secret: "registered-secret",
      token_endpoint_auth_method: "client_secret_basic",
    },
    steps: both,
  },
  "registration-names-post": {
    metadata: { token_endpoint_auth_methods_supported: undefined },
    client: {
      client_secret: "registered-secret",
      token_endpoint_auth_method: "client_secret_post",
    },
    steps: both,
  },
  "registration-names-odd": {
    metadata: { token_endpoint_auth_methods_supported: undefined },
    client: { client_secret: "registered-secret", token_endpoint_auth_method: "private_key_jwt" },
    steps: both,
  },
  "no-proof-we-know": {
    metadata: { token_endpoint_auth_methods_supported: ["private_key_jwt", "tls_client_auth"] },
  },
  "no-proofs": { metadata: { token_endpoint_auth_methods_supported: [] }, steps: both },
  "no-renewing": { metadata: { grant_types_supported: ["authorization_code"] } },
  "registers-approved-only": {
    resource: { authorization_servers: ["https://www.facebook.com/ads"] },
    material: (at) => ({
      oauth: {
        discoveryState: { ...found(at), authorizationServerUrl: "https://www.facebook.com/ads" },
      },
    }),
  },
  "client-of-other-address": {
    material: signedIn({ tokens: undefined, redirectUri: "http://127.0.0.1:53682/callback" }),
    drops: true,
    redirect: "https://app.example/other",
    steps: both,
  },
  "client-without-addresses": {
    material: signedIn({ tokens: undefined, clientInformation: { client_id: "client-old" } }),
    drops: true,
    redirect: "https://app.example/other",
  },
  "native-app": { redirect: "http://127.0.0.1:53682/callback", steps: both },
  "native-app-by-name": { redirect: "http://localhost/callback" },
  "native-app-v6": { redirect: "http://[::1]/callback" },
  "no-redirect": { redirect: null },
  "no-redirect-to-end": { redirect: null, steps: [finish] },

  // Ending.
  "end-alone": { steps: [finish] },
  "end-empty-code": { steps: [begin, { do: "finish", code: "" }] },
  "end-refused": { grant: refuses("invalid_grant", "Code is over"), steps: both },
  "end-refused-client": { grant: refuses("invalid_client", "Who?", 401), steps: both },
  "end-refused-client-once": {
    grant: ({ nth }) => (nth === 1 ? refuses("unauthorized_client", "Not you") : {}),
    steps: both,
  },
  "end-server-error": { grant: refuses("server_error", "Broken", 500), steps: both },
  "end-later": { grant: refuses("temporarily_unavailable", "Later", 503), steps: both },
  "end-unknown-error": { grant: refuses("odd_error", "Odd"), steps: both },
  "end-no-words": { grant: refuses("invalid_request"), steps: both },
  "end-fails": { grant: text(502, "<html>gateway</html>"), steps: both },
  "end-long-page": { grant: text(502, "x".repeat(9_000)), steps: both },
  "end-cut": { grant: () => ({ ...json({ access_token: "x" }), cut: true }), steps: both },
  "end-is-wrong": { grant: { access_token: undefined }, steps: both },
  "end-error-with-200": { grant: json({ error: "invalid_grant" }), steps: both },
  "end-is-no-json": { grant: text(200, "access_token=1"), steps: both },
  "end-with-text-time": { grant: { expires_in: "3600" }, steps: [...both, token] },
  "end-with-odd-time": { grant: { expires_in: "soon" }, steps: both },
  "end-with-null-time": { grant: { expires_in: null }, steps: both },
  "end-with-more": { grant: { id_token: "id", more: 1, scope: undefined }, steps: both },
  "end-with-lower-kind": { grant: { token_type: "bearer" }, steps: [...both, session] },
  "end-without-renewing": { grant: { refresh_token: undefined }, steps: [...both, token] },
  "end-then-use": { steps: [...both, session] },
  "end-waits-for-grant": {
    drops: true,
    material: signedIn({
      tokens: undefined,
      clientInformation: { client_id: "a", redirect_uris: ["https://b.test"] },
    }),
    steps: [begin, { ...finish, stored: { oauth: { tokens: { access_token: "x" } } } }],
  },
  "end-takes-binding": {
    material: client({ client_secret: "own-secret" }),
    steps: (at) => [
      begin,
      {
        ...finish,
        stored: client({ client_secret: "own-secret", authorization_server: `${at.auth}/` }),
      },
    ],
  },
  "end-bound-elsewhere": {
    material: client(),
    steps: [begin, { ...finish, stored: client({ authorization_server: "https://a.test/" }) }],
  },
  "end-not-kept": { answers: [null, null, null, "fail"], steps: both },
  "end-refused-keeping": { answers: [null, null, null, "refuse"], steps: both },
  "begin-not-kept": { answers: ["fail"] },
  "begin-refused-keeping": { answers: ["refuse"] },
  "begin-client-not-kept": { answers: [null, "fail"] },
  "begin-verifier-not-kept": { answers: [null, null, "fail"] },
  "begin-finds-other-grant": {
    answers: [{ tokens: { access_token: "good-other", token_type: "Bearer" }, obtainedAt: 5 }],
  },
  "all-deferred": { defer: "all", steps: [begin, { ...finish, stored: {} }] },
  "grant-deferred": { defer: "pre-grant", steps: both },

  // The person's own client.
  "own-client": { material: client({ client_secret: "own-secret" }), steps: both },
  "own-public-client": { material: client(), steps: both },
  "own-client-scope": { material: client({ scope: "a b" }), steps: both },
  "own-client-empty-scope": { material: client({ scope: "" }) },
  "own-client-params": {
    material: client({
      authorization_params: "?audience=x&prompt=login&audience=y&login_hint=a%40b",
    }),
  },
  "own-client-flow-params": { material: client({ authorization_params: "state=1" }) },
  "own-client-bound": {
    material: (at) => client({ authorization_server: `${at.auth}/` }),
    steps: both,
  },
  "own-client-bound-elsewhere": { material: client({ authorization_server: "https://a.test/" }) },
  "own-client-refused": {
    material: client({ client_secret: "own-secret" }),
    grant: refuses("invalid_client", "own-secret is wrong", 401),
    steps: both,
  },
  "google-client": { material: google(), accepts: () => false },
  "google-other-account": { material: google(), anotherAccount: true },
  "google-own-params": {
    material: (at) => {
      const it = google()(at);
      it.oauthClient.authorization_params = "prompt=none";
      return it;
    },
    anotherAccount: true,
  },

  // A client for everybody.
  "default-client": { defaults: defaults(), fallsBack: false, steps: both },
  "default-client-scope": {
    defaults: defaults({ scope: "all", authorization_params: "audience=x" }),
    fallsBack: false,
    steps: both,
  },
  "default-client-elsewhere": { defaults: defaults({ servers: ["https://a.test"] }), steps: both },
  "default-client-own-token-page": {
    defaults: defaults(),
    fallsBack: false,
    metadata: ({ at }) => ({ token_endpoint: `${at.tool}/token` }),
    steps: both,
  },
  "default-client-refused": {
    defaults: defaults(),
    fallsBack: false,
    grant: refuses("invalid_client", "default-secret is wrong", 401),
    steps: both,
  },

  // Beginning with something kept.
  "still-good": { material: signedIn() },
  "refused-token": { material: signedIn({}, { access_token: "bad" }), steps: [begin] },
  "refused-token-no-renewing": {
    material: signedIn({}, { access_token: "bad", refresh_token: undefined }),
  },
  "refused-token-renews-itself": {
    material: signedIn({}, { access_token: "bad" }),
    renews: false,
  },
  "refused-token-renewal-refused": {
    material: signedIn({}, { access_token: "bad" }),
    grant: refuses("invalid_grant", "Over"),
  },
  "refused-token-renewal-refused-here": {
    material: signedIn({}, { access_token: "bad" }),
    grant: refuses("invalid_grant", "Over"),
    renews: false,
  },
  "refused-token-client-refused-here": {
    material: signedIn({}, { access_token: "bad" }),
    grant: refuses("invalid_client", "Gone", 401),
    renews: false,
  },
  "refused-token-renewal-fails": {
    material: signedIn({}, { access_token: "bad" }),
    grant: text(500, "broken"),
  },
  "refused-token-renewal-fails-here": {
    material: signedIn({}, { access_token: "bad" }),
    grant: text(500, "broken"),
    renews: false,
  },
  "refused-token-not-now-here": {
    material: signedIn({}, { access_token: "bad" }),
    grant: refuses("temporarily_unavailable", "Later", 503),
    renews: false,
  },
  "renewed-still-refused": { material: signedIn(), accepts: () => false },
  "tokens-of-other-server": {
    material: signedIn({}, { access_token: "bad", issuer: "https://a.test" }),
  },
  "client-of-other-server": {
    material: signedIn(
      { clientInformation: { client_id: "x", issuer: "https://a.test" } },
      { access_token: "bad" },
    ),
  },
  "client-of-same-server": {
    material: (at) =>
      signedIn(
        { clientInformation: { client_id: "x", issuer: `${at.auth}/` } },
        { access_token: "bad", issuer: `${at.auth}/` },
      )(at),
  },
  "client-of-odd-server": {
    material: signedIn(
      { clientInformation: { client_id: "x", issuer: 5 } },
      { access_token: "bad", issuer: null },
    ),
  },
  "found-in-part": {
    material: (at) => ({ oauth: { discoveryState: { authorizationServerUrl: at.auth } } }),
    steps: both,
  },
  "found-in-part-gone": {
    material: { oauth: { discoveryState: { authorizationServerUrl: "https://192.0.2.2:1/" } } },
  },
  "found-bad-page": {
    material: { oauth: { discoveryState: { resourceMetadataUrl: "not an address" } } },
  },
  "found-page": {
    material: (at) => ({
      oauth: { discoveryState: { resourceMetadataUrl: `${at.tool}${RESOURCE}/mcp` } },
    }),
  },

  // Servers that ask for nothing until a tool is used.
  "asks-nothing": { accepts: () => true, steps: both },
  "asks-nothing-no-page": { accepts: () => true, resource: text(404) },
  "asks-nothing-no-server": { accepts: () => true, resource: { authorization_servers: [] } },
  "asks-nothing-own-scope": {
    accepts: () => true,
    material: client({ scope: "mine" }),
  },
  "asks-nothing-signed-in": { accepts: () => true, material: signedIn() },
  "asks-nothing-page-once": {
    accepts: () => true,
    resource: ({ count }) => {
      count.page = (count.page ?? 0) + 1;
      return count.page > 1 ? text(500) : {};
    },
  },
  "gone-as-it-begins": { tool: () => undefined },
  "tool-server-fails": { tool: () => text(500, "broken") },
  "tool-server-moves": { tool: () => text(307, "", { location: "https://a.test/mcp" }) },
  "tool-server-forbids": { tool: () => text(403, "no") },
  "tool-server-wants-more": {
    tool: (asked, about) => {
      if (asked.path !== "/mcp") return answers.tool(asked, about);
      return text(403, "", {
        "www-authenticate": 'Bearer error="insufficient_scope", scope="big"',
      });
    },
    material: signedIn(),
  },
  "tool-server-is-no-server": { tool: () => text(200, "<html>", { "content-type": "text/html" }) },
  "with-key-and-headers": {
    material: { secret: "sesame", headers: { "x-team": "a team", Accept: "x/y" } },
    steps: both,
  },
  "on-this-machine": { local: true, steps: both },
  "on-this-machine-with-key": {
    local: true,
    material: { secret: "sesame-street" },
    accepts: () => false,
  },
  "on-this-machine-not-allowed": { local: true, allowPrivate: false },
  "not-allowed-near": { allowPrivate: false },

  // Commands have no address.
  "command-begins": {
    endpoint: null,
    issuer: (at) => at.auth,
    material: (at) =>
      client({ client_secret: "own-secret", authorization_server: `${at.auth}/`, scope: "a" }),
    steps: [{ do: "issuer" }, { do: "issuer", code: "code-1", stored: {} }, token],
  },
  "command-without-client": {
    endpoint: null,
    issuer: (at) => at.auth,
    steps: [{ do: "issuer" }, { do: "issuer", code: "code-1", stored: {} }],
  },
  "command-server-gone": {
    endpoint: null,
    issuer: () => "https://192.0.2.2:1/",
    material: client({ client_secret: "own-secret" }),
    steps: [{ do: "issuer" }],
  },
  "command-with-key": {
    endpoint: null,
    issuer: (at) => at.auth,
    material: { ...client(), secret: "sesame", headers: { a: "b" }, env: { TOKEN: "t0ken" } },
    metadata: { response_types_supported: ["token"] },
    steps: [{ do: "issuer" }],
  },

  // Using what is kept.
  "use-good": { material: signedIn(), asksPerson: false, steps: [token, session] },
  "use-over": { material: signedIn(lapsed), asksPerson: false, steps: [token, session] },
  "use-over-at-once": {
    material: signedIn(lapsed),
    asksPerson: false,
    steps: [{ do: "twice" }, { do: "twice" }],
  },
  "use-over-same-token": {
    material: signedIn(lapsed),
    grant: { refresh_token: undefined },
    asksPerson: false,
    steps: [token],
  },
  "use-over-cannot": {
    material: signedIn(lapsed),
    grant: text(503, "later"),
    asksPerson: false,
    steps: [token, token, session],
  },
  "use-over-ended": {
    material: signedIn(lapsed),
    grant: refuses("invalid_grant", "Over"),
    asksPerson: false,
    steps: [token, session],
  },
  "use-over-client-gone": {
    material: signedIn(lapsed),
    grant: refuses("invalid_client", "Gone", 401),
    asksPerson: false,
    steps: [token, session],
  },
  "use-over-nobody-renews": {
    material: signedIn(lapsed),
    renews: false,
    asksPerson: false,
    steps: [token, session],
  },
  "use-over-without-renewing": {
    material: signedIn(lapsed, { refresh_token: undefined }),
    asksPerson: false,
    steps: [token],
  },
  "use-over-default-gone": {
    material: signedIn({ ...lapsed, clientInformation: undefined }),
    asksPerson: false,
    steps: [token, token],
  },
  "use-over-default": {
    material: signedIn({ ...lapsed, clientInformation: undefined }),
    defaults: defaults(),
    asksPerson: false,
    steps: [token, session],
  },
  "use-over-own-client-elsewhere": {
    material: (at) => ({
      ...signedIn(lapsed)(at),
      ...client({ authorization_server: "https://a.test/" }),
    }),
    asksPerson: false,
    steps: [token, token],
  },
  "use-over-unfound": {
    material: signedIn({ ...lapsed, discoveryState: undefined }),
    asksPerson: false,
    steps: [token],
  },
  "use-over-text-time": {
    material: signedIn(lapsed, { expires_in: "3600" }),
    asksPerson: false,
    steps: [token],
  },
  "use-refused": {
    material: signedIn({}, { access_token: "bad" }),
    asksPerson: false,
    steps: [session, token],
  },
  "use-refused-renewed-elsewhere": {
    material: signedIn({}, { access_token: "bad" }),
    stored: signedIn(),
    asksPerson: false,
    steps: [session],
  },
  "use-refused-ended": {
    material: signedIn({}, { access_token: "bad" }),
    grant: refuses("invalid_grant"),
    asksPerson: false,
    steps: [session, token],
  },
  "use-refused-not-now": {
    material: signedIn({}, { access_token: "bad" }),
    grant: text(500, "broken"),
    asksPerson: false,
    steps: [session, token],
  },
  "use-refused-always": {
    material: signedIn(),
    accepts: () => false,
    asksPerson: false,
    steps: [session, token],
  },
  "use-never-signed-in": { asksPerson: false, steps: [session] },
  "use-never-signed-in-no-redirect": { asksPerson: false, redirect: null, steps: [session] },
  "use-refused-by-events": {
    transport: "sse",
    material: signedIn({}, { access_token: "bad" }),
    asksPerson: false,
    tool: (asked, about) => {
      const isIn = /good/.test(asked.headers.authorization ?? "");
      if (asked.path !== "/mcp" || !isIn) return answers.tool(asked, about);
      const first = event("/mcp", { name: "endpoint" });
      if (asked.method === "GET") return { ...events(first), open: true };
      const { body } = answers.tool(asked, about);
      if (body) about.streams.at(-1).write(event(body, { name: "message" }));
      return text(202);
    },
    steps: [session],
  },
  "use-tool-wants-more": {
    material: signedIn(),
    asksPerson: false,
    tool: (asked, about) => {
      const isList = asked.message?.method === "tools/list";
      if (!isList || about.count.more) return answers.tool(asked, about);
      about.count.more = 1;
      return text(403, "", {
        "www-authenticate": `Bearer error="insufficient_scope", scope="big", resource_metadata="${about.at.tool}${RESOURCE}/mcp"`,
      });
    },
    steps: [session],
  },
  "use-stream-refused": {
    material: signedIn(),
    asksPerson: false,
    // TypeScript signs in again and again, as long as the stream is refused.
    accepts: (given, asked, { count }) => {
      const isFirst = asked.method === "GET" && !count.stream;
      if (isFirst) count.stream = 1;
      return !isFirst && /good/.test(given);
    },
    steps: [session, token],
  },
  "drop-refused": { material: signedIn(), asksPerson: false, steps: [{ do: "refused" }, token] },
  "drop-refused-ended": {
    material: signedIn(),
    grant: refuses("invalid_grant"),
    asksPerson: false,
    steps: [{ do: "refused" }, token],
  },
  "drop-refused-not-now": {
    material: signedIn(),
    grant: text(500),
    asksPerson: false,
    steps: [{ do: "refused" }, token],
  },
  "drop-refused-same": {
    material: signedIn({}, { refresh_token: undefined }),
    asksPerson: false,
    steps: [{ do: "refused" }, token],
  },
  "drop-refused-other-kept": {
    material: signedIn({}, { refresh_token: undefined }),
    answers: [{ tokens: { access_token: "good-other", token_type: "Bearer" }, obtainedAt: 5 }],
    asksPerson: false,
    steps: [{ do: "refused" }, token],
  },
  "drop-refused-none": { asksPerson: false, steps: [{ do: "refused" }] },

  // What signing in would take.
  "needs-nothing": { steps: [{ do: "needs" }] },
  "needs-client": {
    metadata: { registration_endpoint: undefined },
    steps: [{ do: "needs" }],
  },
  "needs-client-proof": {
    metadata: { token_endpoint_auth_methods_supported: ["private_key_jwt"] },
    steps: [{ do: "needs" }],
  },
  "needs-unknown-page": { resource: text(404), steps: [{ do: "needs" }] },
  "needs-page-elsewhere": { anyPage: true, resource: text(500), steps: [{ do: "needs" }] },
  "needs-no-server": { resource: { authorization_servers: [] }, steps: [{ do: "needs" }] },
  "needs-bad-server": { resource: { authorization_servers: ["x"] }, steps: [{ do: "needs" }] },
  "needs-no-metadata": { metadata: text(404), steps: [{ do: "needs" }] },
  "needs-broken-metadata": { metadata: text(500), steps: [{ do: "needs" }] },
  "needs-wrong-metadata": { metadata: { issuer: 5 }, steps: [{ do: "needs" }] },
  "needs-default": {
    metadata: { registration_endpoint: undefined },
    defaults: defaults(),
    steps: [{ do: "needs" }],
  },
  "needs-too-long": { metadata: () => "open", steps: [{ do: "needs" }] },
  "needs-not-allowed": { allowPrivate: false, steps: [{ do: "needs" }] },
};
