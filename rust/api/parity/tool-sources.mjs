// What members add tools from, behind the fake proxy: APIs that describe themselves, the lists that
// services and skills are searched in, and GitHub's sign-in on another device. An API's name says
// what it does: `<world>-<scenario>.apis.example`. What is searched for says what is found.

const API = ".apis.example";
const LISTS = ["integrations.sh", "catalog.example", "skills.sh"];
export const NAMES = [`*${API}`, ...LISTS, "github.com"];
export const isSource = (host) => host.endsWith(API) || NAMES.includes(host);
export const at = (world, name) => `https://${world.tag}-${name}${API}`;

const PETS = {
  openapi: "3.1.0",
  info: { title: "Pets" },
  servers: [{ url: "/v1/" }],
  paths: {
    "/pets/{id}": {
      parameters: [{ name: "id", in: "path", required: true, schema: { type: "integer" } }],
      get: {
        ...{ operationId: "getPet", summary: "Reads a pet" },
        parameters: [
          { name: "fields", in: "query", schema: { type: "array", items: { type: "string" } } },
          { name: "X-Trace", in: "header", schema: { $ref: "#/components/schemas/Trace" } },
        ],
      },
      put: {
        operationId: "savePet",
        requestBody: {
          required: true,
          content: { "application/json": { schema: { $ref: "#/components/schemas/Pet" } } },
        },
      },
    },
  },
  components: {
    schemas: {
      Trace: { type: "string", maxLength: 20 },
      Pet: {
        ...{ type: "object", required: ["name"] },
        properties: { name: { type: "string" }, parent: { $ref: "#/components/schemas/Pet" } },
      },
    },
  },
};
const served = (...servers) => ({ ...PETS, servers });
const YAML = `openapi: "3.0.0"
servers:
  - url: https://pets.apis.example/api
paths:
  /pets:
    get: &reads
      operationId: listPets
      responses: {}
    head: *reads
`;
const type = (name, kind = "SCALAR", ofType = null) => ({ kind, name, ofType });
const field = (name, returns, args = []) => ({
  name,
  description: `Is ${name}`,
  args,
  type: returns,
});
const GRAPH = {
  data: {
    __schema: {
      queryType: { name: "Query" },
      mutationType: { name: "Mutation" },
      types: [
        {
          ...{ kind: "OBJECT", name: "Query" },
          fields: [field("pet", type("Pet", "OBJECT"), [{ name: "id", type: type("ID") }])],
        },
        { kind: "OBJECT", name: "Mutation", fields: [field("feed", type("Boolean"))] },
        {
          kind: "OBJECT",
          name: "Pet",
          fields: [field("id", type("ID")), field("name", type("String"))],
        },
      ],
    },
  },
};
const LARGE = `{"openapi":"3.1.0","rest":"${"x".repeat(2_000_000)}"}`;

/** What an API says of itself. */
const APIS = {
  pets: () => [200, PETS],
  yaml: () => [200, YAML, { "content-type": "application/yaml" }],
  marked: () => [200, `\ufeff${JSON.stringify(PETS)}`],
  elsewhere: () => [200, served({ url: "https://pets.apis.example/v2?a=1" })],
  inside: () => [200, served({ url: "https://10.0.0.1/v2" })],
  "keyed-server": () => [200, served({ url: "https://pets.apis.example/?api_key=x" })],
  bare: () => [200, { openapi: "3.1.0", paths: {} }],
  page: () => [200, "<html>: [", { "content-type": "text/html" }],
  empty: () => [200, ""],
  silent: () => [204, ""],
  moved: ({ path }) => (path === "/there" ? [200, PETS] : [301, "", { location: "/there" }]),
  away: () => [302, "", { location: "https://pets.apis.example/" }],
  inward: () => [302, "", { location: "http://169.254.169.254/" }],
  circles: () => [307, "", { location: "/" }],
  lost: () => [404, "Not here c0vert-key"],
  down: () => [500, "down"],
  large: () => [200, LARGE],
  streamed: () => [200, LARGE, { chunked: true }],
  cut: () => [200, '{"openapi":', { "content-length": "4000" }],
  late: () => [200, PETS, { wait: "16000" }],
  keyed: ({ headers, path }) => {
    const { searchParams } = new URL(path, "https://x");
    const isIn = [headers.authorization, headers["x-key"], searchParams.get("key")].some((it) =>
      it?.endsWith("good-key"),
    );
    return isIn ? [200, PETS] : [401, "Who?"];
  },
  graph: () => [200, GRAPH],
  "graph-failed": () => [200, { errors: [{ message: "Introspection is off for c0vert-key" }] }],
  "graph-null": () => [200, { data: null }],
};

const more = (count, make) => Array.from({ length: count }, (_, index) => make(index));
const auth = (value) => ({ kind: "mcp", slug: "a", url: "https://a.example/mcp", auth: value });
const surfaces = [
  auth({ kind: "none", note: " Free " }),
  auth({ kind: "OAuth2", header: "Authorization: Bearer x" }),
  { ...auth({ kind: "oauth" }), kind: "openapi" },
  { ...auth({ kind: "oauth" }), url: "http://a.example/mcp" },
  { ...auth({ kind: "oauth", header: "X-Key: <key>" }), url: "not one" },
  auth({ kind: "bearer", header: " authorization :  BEARER t" }),
  auth({ kind: "x", header: "Authorization: Basic" }),
  auth({ kind: "x", header: "Authorization: Bearers" }),
  auth({ kind: "x", header: ": a" }),
  auth({ kind: " Token " }),
  auth({ kind: "mixed", note: "n".repeat(600) }),
  auth({ note: "Ask" }),
  auth({ kind: "x" }),
  ...[auth("none"), auth(null), auth([])],
  { ...auth({}), slug: " " },
  { ...auth({}), kind: "MCP" },
  { ...auth({}), kind: "cli", url: "ftp://a.example" },
  { ...auth({}), kind: "graphql", slug: "s".repeat(130), url: " https://A.example/\u00e9 " },
  ...[null, "x", 4],
];
const SERVICES = {
  usual: () => [
    200,
    {
      results: [
        {
          domain: " a.example ",
          name: "A",
          description: "Does a",
          url: "https://a.example",
          surfaces,
        },
        { domain: "b.example", name: " ", description: 4, url: "javascript:x", surfaces: {} },
        ...[{ domain: " " }, { name: "None" }, null, "x"],
        { domain: "d".repeat(300), name: "n".repeat(130), description: "\u{1f600}".repeat(300) },
        { domain: "c.example", surfaces: more(30, (at) => ({ ...auth({}), slug: `${at}` })) },
        { domain: "ninth.example" },
      ],
    },
  ],
  none: () => [200, { results: [] }],
  "no list": () => [200, { results: {} }],
};
const skill = (source, installs, name = "Skill") => ({ id: `${source}/s`, name, source, installs });
const SKILLS = {
  usual: () => [
    200,
    {
      skills: [
        skill("Acme/Tools", 5, " First "),
        skill("acme/tools", 9.7, "Second"),
        skill("ACME/tools", 9, "Third"),
        ...[skill("acme/none", -4), skill("acme/text", "9")],
        { ...skill(" acme/spaced ", 1), id: "  " },
        { ...skill("acme/long", 1), id: "i".repeat(300), name: "\u{1f600}".repeat(70) },
        ...[skill("acme", 1), skill("a/b/c", 1), skill("a/../b", 1), skill("a/..", 1)],
        ...[skill("acme/x y", 1), skill("acme/unnamed", 1, " "), skill("acme/number", 1, 4)],
        ...[null, "x", { name: "x" }],
        ...more(12, (at) => skill(`many/${at}`, at)),
      ],
    },
  ],
  none: () => [200, { skills: [] }],
  "no list": () => [200, { skills: "x" }],
  huge: () => [200, { skills: [skill("acme/huge", 1e300)] }],
};
/** How a list that is searched fails. */
const FAILS = {
  marked: () => [200, `\ufeff${JSON.stringify({ results: [], skills: [] })}`],
  null: () => [200, null],
  html: () => [200, "<html>"],
  silent: () => [204, ""],
  moved: () => [302, "", { location: "https://github.com/" }],
  same: () => [304, ""],
  refused: () => [403, { error: "no" }],
  down: () => [503, "down"],
  large: () => [200, JSON.stringify({ results: [], skills: [], rest: "x".repeat(1_000_000) })],
  streamed: () => [200, "x".repeat(1_100_000), { chunked: true }],
  cut: () => [200, '{"results":[', { "content-length": "4000" }],
  late: () => [200, "{}", { wait: "6000" }],
};

const BEGUN = {
  ...{ device_code: "waits", user_code: "ABCD-1234", expires_in: 600, interval: 7 },
  verification_uri: "https://github.com/login/device",
};
/** What GitHub answers who begins to sign in, by what a step says of it. */
const BEGINS = {
  usual: () => [200, BEGUN],
  texts: () => [200, { ...BEGUN, expires_in: " 60 ", interval: "0x5" }],
  usually: () => [200, { ...BEGUN, expires_in: undefined, interval: undefined }],
  spaced: () => [200, { ...BEGUN, verification_uri: " https://github.com/Login " }],
  coded: () => [200, { ...BEGUN, device_code: "good-key" }],
  form: () => [200, "device_code=x&user_code=y"],
  null: () => [200, null],
  codeless: () => [200, { ...BEGUN, device_code: "" }],
  insecure: () => [200, { ...BEGUN, verification_uri: "http://github.com/login" }],
  relative: () => [200, { ...BEGUN, verification_uri: "/login" }],
  fraction: () => [200, { ...BEGUN, interval: 0.5 }],
  zero: () => [200, { ...BEGUN, expires_in: 0 }],
  refused: () => [404, BEGUN],
  cut: () => [200, "{", { "content-length": "4000" }],
};
const pending = (error, extra) => [200, { error, ...extra }];
/** What it answers who asks whether the code was entered, by the code of the device. */
const ENTERED = {
  waits: () => pending("authorization_pending"),
  slow: () => pending("slow_down", { interval: "10" }),
  slower: () => pending("slow_down"),
  slowest: () => pending("slow_down", { interval: -1 }),
  ended: () => pending("expired_token"),
  denied: () => pending("access_denied"),
  odd: () => pending("incorrect_client_credentials"),
  number: () => pending(4),
  nothing: () => [200, {}],
  empty: () => [200, { access_token: "" }],
  array: () => [200, []],
  html: () => [500, "<html>"],
  failing: () => [500, { error: "authorization_pending" }],
};

let begins = "usual";
/** Says how the next sign-in begins. */
export const begin = (word) => () => {
  begins = word;
};

const asked = [];
const KEPT = ["accept", "authorization", "content-type", "user-agent", "x-key", "x-more"];
const of = (answers, word) => (answers[word] ?? (() => [404, "Unknown"]))();

/** The status, the body and the headers of what is answered. */
export function answer({ method, host, path, headers, body }) {
  const kept = Object.fromEntries(KEPT.map((name) => [name, headers[name]]));
  asked.push({ host, line: [method, host, path, kept, body] });
  if (host.endsWith(API)) {
    const kind = host.slice(0, -API.length).replace(/^[tr]0\w+?x-/, "");
    return (APIS[kind] ?? APIS.lost)({ headers, path });
  }
  if (host === "github.com") {
    const code = new URLSearchParams(body).get("device_code");
    if (path === "/login/device/code") return of(BEGINS, begins);
    return ENTERED[code]?.() ?? [200, { access_token: code }];
  }
  const word = new URL(path, "https://x").searchParams.get("q");
  return of({ ...FAILS, ...(host === "skills.sh" ? SKILLS : SERVICES) }, word);
}

/** What the APIs of a world were asked, in order. */
export const requests = (world) =>
  asked.filter(({ host }) => host.startsWith(world.tag)).map(({ line }) => line);
/** What the hosts that both worlds share were asked: the same by one as by the other. */
export function shared(hosts) {
  const lines = asked.filter(({ host }) => hosts.includes(host)).map(({ line }) => line);
  return lines.map((line) => JSON.stringify(line));
}
