import { VALUES } from "./wrong.mjs";

// Descriptions of APIs and the settings people enter for them, put together at random.

export const choose = (pick) => {
  const one = (...list) => list[pick(list.length)];
  return {
    one,
    /** One of these, seldom one of the others. */
    seldom: (usual, others) => one(...(pick(25) ? usual : others)),
    /** Few of these fields, or many. */
    some: (fields, often = 3) =>
      Object.fromEntries(
        Object.entries(fields)
          .filter(() => pick(often) === 0)
          .map(([name, value]) => [name, typeof value === "function" ? value() : value]),
      ),
    list: (most, make) => Array.from({ length: pick(most + 1) }, make),
  };
};

/** What GraphQL's own names hold when they hold nothing useful. Only JavaScript goes on with a
 * number for a name or a type. */
const NOTHING = { name: [null, "", "x"], type: [null, {}], ofType: [null, {}] };

/** Puts something else in a few places. */
export function spoiled(pick, value, places, others = {}) {
  const holders = [];
  const walk = (held) => {
    if (!held || typeof held !== "object") return;
    for (const key of Object.keys(held)) {
      holders.push([held, key]);
      walk(held[key]);
    }
  };
  for (let place = 0; place < places; place += 1) {
    holders.length = 0;
    walk(value);
    const [held, key] = holders[pick(holders.length)] ?? [];
    if (!held) break;
    if (pick(5) === 0 && !Array.isArray(held)) delete held[key];
    else {
      const values = Object.hasOwn(others, key) ? others[key] : VALUES;
      held[key] = structuredClone(values[pick(values.length)]);
    }
  }
  return value;
}

const NAMES = ["id", "name", "Kind", "2", "10", "a/b", "~x", "né", ""];
const PARTS = ["Pet", "Owner", "Loop", "a/b", "~t", "List", "10", "Un known"];
const escaped = (name) => name.replaceAll("~", "~0").replaceAll("/", "~1");

function schemas(pick) {
  const { one, some, list } = choose(pick);
  const text = () => one("", "A text.", "Another", "ü €😀");
  const named = () => ({ $ref: `#/components/schemas/${encoded(one(...PARTS))}` });
  const encoded = (name) => (pick(2) ? escaped(name) : encodeURIComponent(escaped(name)));
  const number = () => one(0, 1, -1, 2.5, 10, 100, 1e21, -0);
  const value = () => one("a", "b", "c", 1, 2, null, true, [1], [1], { a: 1 }, { a: 1 });
  const bounds = () =>
    some(
      {
        minimum: number,
        maximum: number,
        exclusiveMinimum: () => one(true, 1, 5),
        exclusiveMaximum: number,
        minItems: number,
        maxItems: number,
        minLength: number,
        maxLength: number,
        minProperties: number,
        maxProperties: number,
      },
      6,
    );
  const notes = () =>
    some(
      {
        description: text,
        title: text,
        default: value,
        example: value,
        examples: () => list(2, value),
        deprecated: () => one(true, false),
        readOnly: true,
        writeOnly: true,
        $comment: text,
        "x-own": value,
        nullable: true,
        format: () => one("int32", "date"),
        pattern: "^a",
      },
      9,
    );
  const properties = (depth) =>
    Object.fromEntries(list(3, () => [one(...NAMES), schema(depth + 1)]));
  const schema = (depth = 0) => {
    if (depth > 3 || pick(20) === 0) return one({}, true, false, { type: "string" }, named());
    const plain = {
      ...some({ type: () => one("object", "array", "string", "integer", ["string", "null"]) }, 2),
      ...some({ enum: () => list(4, value), const: value }, 8),
      ...bounds(),
      ...notes(),
      ...some(
        {
          properties: () => properties(depth),
          required: () => list(3, () => one(...NAMES, 1)),
          items: () => (pick(6) ? schema(depth + 1) : list(2, () => schema(depth + 1))),
          additionalProperties: () => (pick(2) ? pick(2) === 0 : schema(depth + 1)),
          unevaluatedProperties: () => one(true, false, {}),
          patternProperties: () => ({ [one("^a", "^b")]: schema(depth + 1) }),
          $defs: () => properties(depth),
          definitions: () => properties(depth),
          dependentSchemas: () => properties(depth),
          not: () => schema(depth + 1),
          if: () => schema(depth + 1),
          propertyNames: () => schema(depth + 1),
          prefixItems: () => list(2, () => schema(depth + 1)),
        },
        7,
      ),
      ...some(
        {
          allOf: () => list(2, () => schema(depth + 1)),
          anyOf: () => list(2, () => schema(depth + 1)),
          oneOf: () => list(2, () => schema(depth + 1)),
        },
        10,
      ),
    };
    if (pick(3)) return plain;
    // A name, sometimes with more beside it.
    const name = pick(20) ? named().$ref : one("#", "#/", "other.yaml#/x", "#/paths/~1a/get", 5);
    const ref = { $ref: name };
    return pick(2) ? ref : one({ ...ref, ...plain }, { ...plain, ...ref });
  };
  return { schema, named, text };
}

const PATHS = ["/pets", "/pets/{id}", "/a", "/{a}/{b}", "/2", "/né"];
const CALLS = ["get", "post", "put", "patch", "delete", "head", "GET", "parameters"];
const IDS = ["listPets", "getPet", "", "né", "add pet", "op-7"];
const KINDS = [
  "application/json",
  "application/vnd.api+json",
  "Application/Merge-Patch+JSON; charset=utf-8",
  "application/jsonl",
  "application/json; v=1",
  "text/plain",
  `application/${"y".repeat(130)}+json`,
];

function servers(pick) {
  const { seldom, some, list } = choose(pick);
  const usual = [
    "https://api.test",
    "https://api.test/v2/",
    "/v2",
    "v2",
    "../up",
    "?a=1",
    "https://{host}.test/{path}",
    "//other.test/x",
    "HTTPS://API.test/Ü x",
  ];
  const others = [
    "",
    "{scheme}://api.test",
    "http://[bad",
    "https://api.test/?api_key=1",
    `https://api.test/${"p".repeat(2_040)}`,
    "/{none}",
    "https://api.test/{long}{long}{long}",
    5,
  ];
  const url = () => seldom(usual, others);
  const variable = (...values) => some({ default: () => seldom(values, [5]) }, 1);
  const variables = () => ({
    host: variable("one", "two"),
    path: variable("", "v1", "{host}", "$1$&"),
    scheme: variable("https", "HTTPS"),
    long: variable("l".repeat(1_000)),
  });
  const server = () => ({ url: url(), variables: variables(), ...some({ description: "x" }) });
  return list(2, server);
}

/** An OpenAPI document. */
export function described(pick) {
  const { one, seldom, some, list } = choose(pick);
  const { schema, text } = schemas(pick);
  const parameter = () => ({
    name: seldom(["id", "limit", "filter", "X-Trace", "x-region", "2", "né"], BAD),
    ...some({ in: () => one("query", "query", "header", "path", "cookie", "body") }, 1),
    ...some({ schema }, 1),
    ...some({
      description: text,
      required: () => one(true, false, "yes"),
      style: () => one("form", "deepObject", "simple", null),
      explode: () => one(true, false),
    }),
  });
  const BAD = ["Authorization", "Host", "bad name", "X-Token", ""];
  const held = (name, make) => (pick(4) ? make() : { $ref: `#/components/${name}/${pick(4)}` });
  const parameters = () => list(4, () => held("parameters", parameter));
  const body = () => ({
    content: Object.fromEntries(
      list(2, () => [one(KINDS[0], KINDS[0], ...KINDS), some({ schema }, 1)]),
    ),
    ...some({ required: () => one(true, true, false, 1), description: text }, 2),
  });
  const operation = () => ({
    ...(pick(12) ? { operationId: seldom([...IDS, `op${pick(1_000)}`], ["x".repeat(161)]) } : {}),
    ...some({ description: text, summary: text, parameters }, 2),
    ...some({ requestBody: () => held("requestBodies", body) }, 2),
    ...some({ responses: { 200: { description: "ok" } } }),
  });
  const path = () => ({
    ...some({ parameters }),
    ...Object.fromEntries(list(3, () => [one(...CALLS, ...CALLS.slice(0, 5)), operation()])),
  });
  const several = (make) => Object.fromEntries([0, 1, 2].map((index) => [index, make()]));
  // More operations than are kept.
  const many = () =>
    Object.fromEntries(Array.from({ length: 120 }, (_, index) => [`/${index}`, path()]));
  const document = {
    openapi: "3.1.0",
    ...some({ servers: () => servers(pick) }, 2),
    paths: pick(60)
      ? Object.fromEntries(list(4, () => [seldom(PATHS, ["no-slash", "7", ""]), path()]))
      : many(),
    components: {
      schemas: Object.fromEntries(PARTS.slice(0, 7).map((name) => [name, schema()])),
      parameters: several(() => held("parameters", parameter)),
      requestBodies: several(() => held("requestBodies", body)),
    },
  };
  // A text that takes most of what one tool may take.
  if (pick(8) === 0) document.components.schemas.Pet = { description: "d".repeat(pick(24_000)) };
  return pick(3) ? document : spoiled(pick, document, 1 + pick(3));
}

const SCALARS = ["String", "Int", "Long", "Float", "Boolean", "ID", "Date"];
const OBJECTS = ["Query", "Mutation", "Pet", "Owner", "Node"];
const INPUTS = ["PetInput", "Filter", "Deep"];

/** What a GraphQL API says of itself. */
export function introspected(pick) {
  const { one, seldom, some, list } = choose(pick);
  const text = () => seldom(["", "A text.", null, "é"], [5]);
  const wrapped = (kind) => {
    const inner = kind;
    if (pick(3) === 0) return { kind: "NON_NULL", name: null, ofType: inner };
    if (pick(5) === 0) return { kind: "LIST", name: null, ofType: wrapped(inner) };
    return inner;
  };
  const scalar = () => ({ kind: "SCALAR", name: one(...SCALARS), ofType: null });
  const chosen = () => ({ kind: "ENUM", name: one("Color", "Empty"), ofType: null });
  const input = () =>
    wrapped(
      one(scalar(), scalar(), chosen(), {
        kind: "INPUT_OBJECT",
        name: one(...INPUTS, "Unknown"),
        ofType: null,
      }),
    );
  const output = () =>
    wrapped(
      one(
        scalar(),
        scalar(),
        chosen(),
        { kind: "OBJECT", name: one(...OBJECTS), ofType: null },
        { kind: "UNION", name: one("Either", "Neither"), ofType: null },
        { kind: "INTERFACE", name: "Node", ofType: null },
      ),
    );
  const NAMES = ["id", "name", "pets", "owner", "2", "x", "né", "__secret", "", "constructor"];
  const argument = () => ({
    name: one("id", "filter", "first", "3", "né", ""),
    type: input(),
    ...some({ description: text, defaultValue: () => one(null, "1", '""') }, 2),
  });
  // Two of one name would be needed twice, which only TypeScript then says.
  const given = (most) => [...new Map(list(most, argument).map((one) => [one.name, one])).values()];
  const field = () => ({
    name: pick(4) ? one(...NAMES) : `field${pick(300)}`,
    type: output(),
    args: pick(3) ? [] : given(3),
    ...some({ description: text }, 2),
  });
  const of = (kind, name, rest) => ({ kind, name, ...rest });
  const possible = () => ({ kind: one("OBJECT", "OBJECT", "INTERFACE"), name: one(...OBJECTS) });
  const most = pick(20) ? 5 : 140;
  const types = [
    ...SCALARS.map((name) => of("SCALAR", name)),
    of("ENUM", "Color", { enumValues: [{ name: "RED" }, { name: "" }, { name: "BLUE" }] }),
    of("ENUM", "Empty", { enumValues: one([], null) }),
    ...OBJECTS.map((name) =>
      of(name === "Node" ? "INTERFACE" : "OBJECT", name, { fields: list(most, field) }),
    ),
    ...INPUTS.map((name) => of("INPUT_OBJECT", name, { inputFields: given(5) })),
    of("UNION", "Either", { possibleTypes: list(4, possible) }),
    of("UNION", "Neither", { possibleTypes: null }),
  ];
  // Names long enough that not all of them fit what is asked back.
  if (pick(10) === 0)
    types.find((type) => type.name === "Pet").fields = Array.from({ length: 80 }, (_, index) => ({
      ...field(),
      name: `f${index}${"n".repeat(pick(200))}`,
    }));
  const schema = {
    queryType: { name: "Query" },
    mutationType: one(null, { name: "Mutation" }, { name: "Mutation" }, { name: "None" }),
    types,
  };
  const answer = pick(5) ? { data: { __schema: schema } } : { __schema: schema };
  if (pick(30) === 0) answer.errors = one([], [{ message: "Not allowed" }], [{}], [null], "x");
  return pick(3) ? answer : spoiled(pick, answer, 1 + pick(3), NOTHING);
}

const HEADERS = [
  "X-Region",
  "accept",
  "Accept",
  "Authorization",
  "x-api_key",
  "Host",
  "bad name",
  "bad token",
  "",
  "x".repeat(121),
  `token${"x".repeat(121)}`,
  "2",
  "constructor",
];
const WORDS = ["", "plain", "né", "a\nb", "€", "v".repeat(2_049), "\t x"];

/** What a person enters for an API without a description of it. */
export function settled(pick) {
  const { one, seldom, some, list } = choose(pick);
  const long = (length) => "l".repeat(length + 1);
  const name = () => seldom(["X-Region", "accept", "Accept", "2", "constructor"], HEADERS);
  const auth = () =>
    some({ type: () => seldom(["none", "bearer", "header", "query"], ["basic"]), name }, 2);
  const headers = () =>
    Object.fromEntries(list(3, () => [name(), seldom(["", "plain", "né", "\t x"], WORDS)]));
  const words = (usual, others) => () => list(3, () => seldom(["id", "limit", ...usual], others));
  const operation = () => ({
    id: seldom(["a", "b"], ["", long(160)]),
    method: seldom(["GET", "POST", "PUT", "PATCH", "DELETE"], ["get", "HEAD"]),
    path: seldom(["/a", "/a/{id}"], ["a", "", `/${long(2_047)}`]),
    ...some({
      name: () => seldom(["A"], ["", long(160)]),
      description: () => seldom(["", "Says"], [long(2_000)]),
      inputSchema: () =>
        seldom([{}, { type: "object", 2: 1, 1: { b: [1.5] } }, { x: null }], [[], "x"]),
      readOnly: () => one(true, false),
      queryParameters: words([], ["", long(120)]),
      formObjectQueryParameters: words([], [""]),
      commaSeparatedQueryParameters: words([], [""]),
      headerParameters: words(["X-A"], [...HEADERS, "Proxy-Authorization"]),
      bodyMediaType: () =>
        seldom(["application/x+json"], ["text/plain", `application/${long(120)}`]),
      other: 1,
    }),
  });
  const most = pick(30) ? 3 : 101;
  const config = {
    ...some({ auth, headers }, 1 + pick(2)),
    ...(pick(30) ? { operations: list(most, operation) } : {}),
    ...some({ preset: "x", other: 1 }),
  };
  return pick(3) ? config : spoiled(pick, config, 1 + pick(3));
}
