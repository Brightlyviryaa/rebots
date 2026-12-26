import { json, text } from "./server.mjs";
import { client, defaults, signedIn } from "./sign-in-scenarios.mjs";
import { change, random, VALUES } from "./wrong.mjs";

// Sign-ins where a few places of the pages, clients and tokens that servers give are wrong,
// chosen at random.

const ADDRESSES = [
  "https://a.test",
  "http://a.test/x",
  "https://a.test/#x",
  "https://u:p@a.test",
  "javascript:alert(1)",
  "data:,x",
  "https://192.0.2.2:1",
  "http://127.0.0.1:1/x",
  "https://192.0.2.2:2/",
  "//a.test",
  "https://a.test/?a=1&a=2",
  " https://a.test ",
  "HTTPS://A.TEST",
  "",
];
const WORDS = [
  "none",
  "client_secret_post",
  "client_secret_basic",
  "S256",
  "code",
  "offline_access",
  "refresh_token",
  "read write",
  "Bearer",
  "secret-value",
  " x ",
  "3600",
  "0",
  "1e3",
];
const values = [
  ...VALUES,
  ...ADDRESSES,
  ...WORDS,
  ...WORDS.map((word) => [word]),
  ["none", "S256"],
  ["offline_access", "read"],
];
const NAMES = [
  "issuer",
  "resource",
  "authorization_servers",
  "scopes_supported",
  "authorization_endpoint",
  "token_endpoint",
  "registration_endpoint",
  "token_endpoint_auth_methods_supported",
  "code_challenge_methods_supported",
  "client_secret",
  "client_secret_expires_at",
  "token_endpoint_auth_method",
  "redirect_uris",
  "client_uri",
  "jwks",
  "software_statement",
  "expires_in",
  "id_token",
  "scope",
  "error",
  "error_description",
  "client_id_metadata_document_supported",
  "service_documentation",
  "dpop_signing_alg_values_supported",
];
const begin = { do: "begin" };
const finish = { do: "finish", code: "code-1" };
const token = { do: "token" };
const session = { do: "session" };
const lapsed = { obtainedAt: 1 };
const kinds = [
  { steps: [begin, finish, token] },
  { steps: [begin, finish, session] },
  { material: client({ client_secret: "own-secret" }), steps: [begin, finish] },
  { defaults: defaults(), fallsBack: false, steps: [begin, finish] },
  { accepts: () => true, steps: [begin, finish] },
  { material: signedIn({}, { access_token: "bad" }), steps: [begin] },
  { material: signedIn({}, { access_token: "bad" }), renews: false, steps: [begin] },
  { material: signedIn(lapsed), asksPerson: false, steps: [token, session] },
  { steps: [{ do: "needs" }] },
];

export function wrongSignIns(count, first) {
  const scenarios = {};
  for (let seed = first; seed < first + count; seed += 1) {
    const chance = random(seed);
    const kind = kinds[chance(kinds.length)];
    const parts = ["resource", "metadata", "client", "grant"];
    const chosen = parts[chance(parts.length)];
    const wrong = (part) => (about) => {
      const page = structuredClone(about.usually);
      // The same for both sides, whatever each asked before.
      const nth = part === "grant" || part === "client" ? about.nth : 1;
      const pick = random(seed * 7919 + part.length * 31 + nth);
      if (part !== chosen && pick(4) > 0) return page;
      const way = pick(12);
      if (way === 0) return text([204, 400, 401, 403, 404, 429, 500, 503][pick(8)], "");
      if (way === 1) {
        const status = [400, 401, 403, 429, 500][pick(5)];
        const codes = ["invalid_grant", "invalid_client", "invalid_scope", "x", 5, "server_error"];
        const said = { error: codes[pick(codes.length)], error_description: values[pick(40)] };
        return json(said, {}, status);
      }
      if (way === 2) return text(200, ["", "[]", "null", "{", '"x"', "<p>"][pick(6)]);
      for (let left = 1 + pick(3); left > 0; left -= 1) change(page, pick, values, NAMES);
      return json(page, {}, pick(8) ? 200 : 201);
    };
    const own = Object.fromEntries(parts.map((part) => [part, wrong(part)]));
    scenarios[`wrong-${seed}`] = { ...kind, ...own };
  }
  return scenarios;
}
