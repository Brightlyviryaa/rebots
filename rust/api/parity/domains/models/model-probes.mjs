// What a member's own server or a provider of the catalog lists before it is connected. Run by
// name, as both APIs then reach only the servers that providers.mjs stands in for.
import { asked } from "../../providers.mjs";
import { call, connect, key, saved, server } from "./models.mjs";

const FAR = "https://models.example.com";
const NEAR = "http://127.0.0.1:3954";
/** An address whose first word says what it answers. */
const at =
  (word, host = FAR) =>
  (world) =>
    `${host}/${world.tag}/${word}/v1`;
const PEOPLE = {
  asks: () => [],
  // Keys and headers saved for some of the addresses.
  saves: (world) => {
    const of = (word, extra) => server({ baseUrl: at(word)(world), ...extra });
    const own = "openai-compatible";
    return [
      [own, of("list", { apiKey: "key-of-the-first" }), { model: "a" }],
      [
        own,
        of("list", { apiKey: "key-of-the-second", headers: { "x-more": "header-of-the-second" } }),
      ],
      [own, of("echo", { headers: { "x-more": "header-that-was-saved" } })],
      [own, false],
      [own, of("empty")],
      [own, server({ baseUrl: "https://ollama.com/v1", apiKey: `${world.tag}-saved` })],
      ["openai", key({ key: "not-of-a-server" })],
      [own, null],
    ];
  },
  barred: () => [],
};

export async function seed(world) {
  for (const [person, connections] of Object.entries(PEOPLE)) {
    await world.person(person);
    await world.organization(`org-${person}`, { [person]: "owner" });
    await world.space(`space-${person}`, `org-${person}`, [person], { isDefault: true });
    await world.session(person, person, `org-${person}`);
    for (const [index, connection] of connections(world).entries())
      await connect(world, person, connection, index);
  }
  const barred = `UPDATE "organization" SET "allowPersonalModels" = false WHERE "id" = $1`;
  await world.owner.query(barred, [world.id("org-barred")]);
}

const probe = (as, name, url, extra = {}, more = {}) =>
  call(
    "models/probeOpenAiCompatible",
    as,
    (world) => ({
      baseUrl: typeof url === "function" ? url(world) : url,
      ...(typeof extra === "function" ? extra(world) : extra),
    }),
    { name: `probe ${as} ${name}`, ...more },
  );
const list = (word, extra, name = "") => probe("asks", `${word} ${name}`, at(word), extra);
const catalog = (provider, word, as = "asks") =>
  call("models/probeCatalog", as, (world) => ({ provider, apiKey: `${world.tag}-${word}` }), {
    name: `catalog ${as} ${provider} ${word}`,
  });
const WORDS = `list models none null empty blank html marked silent 300 304 moved 401 404 500 full
  over known long widest large huge chunks cut late echo pages`;
const anthropic = { apiProtocol: "anthropic-messages" };
const KEY = "secret-key-of-the-member";

export const steps = [
  probe("barred", "where none may be used", at("list"), {}, { before: saved(null) }),
  ...WORDS.split(/\s+/).map((word) => list(word)),
  ...["", "models", "ftp://models.example.com", "https://user:word@models.example.com/v1"].map(
    (url) => probe("asks", `at ${url}`, url),
  ),
  ...["http://169.254.169.254/v1", "http://metadata.google.internal", "http://10.0.0.8/v1"].map(
    (url) => probe("asks", `at ${url}`, url),
  ),
  probe("asks", "in the clear", "http://models.example.com/list/v1", { apiKey: "k" }),
  probe("asks", "headers in the clear", "http://models.example.com/list/v1", {
    headers: { "x-more": "one" },
  }),
  // What is sent, and what a server may not repeat.
  list("list", { apiKey: ` ${KEY} ` }, "with a key"),
  list("list", { apiKey: "short" }, "with a short key"),
  list("list", { apiKey: "Bee" }, "named as its key"),
  list("echo", { apiKey: KEY }),
  list(
    "echo",
    { apiKey: KEY, headers: { "x-more": "Token abcd1234", " x-other ": " y " } },
    "headers",
  ),
  list("echo", { headers: { "x-more": "plain words here" } }, "headers alone"),
  list("echo", { headers: { "x-more": "x", "x-other": "short" } }, "short headers"),
  list("401", { headers: { "x-more": "x" } }, "short headers"),
  list("401", { headers: { "x-more": "returned" } }, "an echoed header"),
  list("500", { apiKey: "server returned" }, "an echoed key"),
  list("list", { apiKey: "k\u00e9y-of-the-member" }, "beyond ASCII"),
  list("list", { apiKey: "key\u2026of-the-member" }, "beyond a byte"),
  list("list", { apiKey: "key\nof-the-member" }, "of two lines"),
  list("list", { apiKey: "key\u0001of-the-member" }, "with a control"),
  list("list", { headers: { cookie: "x" } }, "a header it may not send"),
  list("list", { headers: { "x-more": "a", "X-MORE": "b" } }, "a header twice"),
  // Pages, as Anthropic's have them.
  ...["pages", "circles", "lost", "bare", "more", "list"].map((word) =>
    list(word, anthropic, "paged"),
  ),
  list("echo", { ...anthropic, apiKey: KEY }, "paged with a key"),
  list("pages", { apiProtocol: "responses" }, "of one page"),
  // Known services.
  probe("asks", "ollama without a key", "https://ollama.com"),
  ...["fine", "refused", "down"].flatMap((word) => [
    probe("asks", `ollama ${word}`, "https://ollama.com/v1", (world) => ({
      apiKey: `${world.tag}-${word}`,
    })),
    probe("asks", `deepinfra ${word}`, "https://api.deepinfra.com/v1/openai/", (world) => ({
      apiKey: `${world.tag}-${word}`,
    })),
  ]),
  probe("asks", "ollama in the clear", "http://ollama.com"),
  probe("asks", "concentrate", "https://api.concentrate.ai"),
  // What was saved for the same address.
  probe("saves", "as saved", at("list")),
  probe("saves", "as saved elsewhere", (world) => `${at("list")(world)}/models/`),
  probe("saves", "a key of its own", at("list"), { apiKey: KEY }),
  probe("saves", "headers of its own", at("list"), { headers: { "x-more": "another-header" } }),
  probe("saves", "both of its own", at("list"), { apiKey: KEY, headers: {} }),
  probe("saves", "a connection's", at("list"), (world) => ({
    credentialId: world.id("saves-connection-1"),
  })),
  probe("saves", "another address's", at("list"), (world) => ({
    credentialId: world.id("saves-connection-2"),
  })),
  probe("saves", "of nobody", at("list"), { credentialId: "x" }),
  probe("saves", "saved headers alone", at("echo")),
  probe("saves", "nothing saved", at("empty")),
  probe("saves", "a known service", "https://ollama.com/v1"),
  // Servers on the operator's own network.
  probe("asks", "nearby", at("list", NEAR)),
  probe("asks", "nearby with a key", at("echo", NEAR), { apiKey: KEY }),
  probe("asks", "nearby by name", at("list", "http://localhost:3954")),
  probe("asks", "nearby but not there", "http://127.0.0.1:3955/v1"),
  probe("asks", "nearby on another service's port", "http://127.0.0.1:25/v1"),
  probe("asks", "nearby by a name that leads away", "http://printer.local/v1"),
  // Providers of the catalog.
  ...["full", "refused", "strange", "empty", "broken", "huge", "moved", "down"].map((word) =>
    catalog("groq", word),
  ),
  catalog("openrouter", "refused"),
  catalog("openrouter", "full"),
  catalog("deepinfra", "fine"),
  catalog("deepinfra", "refused"),
  catalog("anthropic", "full"),
  catalog("azure-openai-responses", "full"),
  catalog("openai-compatible", "full"),
  catalog("nope", "full"),
  catalog("groq", "with a space"),
  catalog("groq", "\u2026"),
  catalog("groq", "full", "barred"),
];

export const tables = ["user_model_credentials", "security_events"];

/** What was asked of servers for one of the two. */
export const requests = (world) => asked.filter((text) => text.includes(world.tag)).sort();
