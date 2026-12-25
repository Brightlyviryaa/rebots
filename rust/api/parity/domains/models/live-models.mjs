// What model providers list for a member's own keys and accounts now. Run by name, as both APIs
// then reach only the providers that providers.mjs stands in for.
import { asked, token } from "../../providers.mjs";
import { DAY } from "../../world.mjs";
import { call, choice, connect, key, oauth, saved } from "./models.mjs";

const groq = (word, more) => [(tag) => ["groq", key({ key: `${tag}-${word}` }), more]];
const router = (word, more) => [(tag) => ["openrouter", key({ key: `${tag}-${word}` }), more]];
const account = (plan, { expired, ended, name = plan, ...settings } = {}, more = {}) => [
  (tag) => {
    const id = `${tag}-account-${name}`;
    const credential = {
      access: token(expired ? "strange" : plan, id),
      refresh: ended ? `${id}|-ended` : `${id}|-${plan}`,
      expires: expired ? 5 : Date.now() + 9 * DAY,
      accountId: id,
    };
    return ["openai-codex", oauth(settings, credential), more];
  },
];
const PEOPLE = {
  full: groq("full", { model: "openai/gpt-oss-safeguard-20b" }),
  other: [...groq("full"), ...groq("other", { model: "only-here" })],
  strange: groq("strange"),
  empty: groq("empty"),
  refused: router("refused"),
  routed: router("full"),
  broken: groq("broken"),
  huge: groq("huge"),
  moved: groq("moved"),
  down: groq("down"),
  set: [
    (tag) => {
      const models = { "new-9": { images: true, reasoning: true }, "new-10": { reasoning: false } };
      return ["groq", key({ key: `${tag}-full`, models }), {}];
    },
  ],
  plus: account("plus"),
  both: [...account("plus"), ...account("pro", {}, { model: "gpt-pro-only" })],
  odd: [...account("odd"), ...account("strange", { name: "unlike" })],
  late: account("plus", { expired: true, maxTokens: 9 }),
  ended: account("plus", { expired: true, ended: true }),
  left: account("plus", { reconnectRequired: true }),
};

export async function seed(world) {
  for (const [person, connections] of Object.entries(PEOPLE)) {
    await world.person(person);
    await world.organization(`org-${person}`, { [person]: "owner" });
    await world.space(`space-${person}`, `org-${person}`, [person], { isDefault: true });
    await world.session(person, person, `org-${person}`);
    for (const [index, of] of connections.entries())
      await connect(world, person, of(world.tag), index);
  }
  await world.bot("picks", "full", "space-full", { modelProvider: "groq", modelId: "new-11" });
  await choice(world, "full", {
    provider: "groq",
    modelId: "whisper-new",
    role: "computer",
  });
  await choice(world, "plus", { provider: "openai-codex", modelId: "gpt-new", credentialId: 0 });
}

const wait = (ms) => () => new Promise((resolve) => setTimeout(resolve, ms));
const own = (as, index, provider, modelId, extra) => (world) => ({
  role: "main",
  primary: {
    provider,
    modelId,
    credentialId: world.id(`${as}-connection-${index}`),
    ...extra,
  },
});
const set = (name, as, input) =>
  call("models/setRole", as, input, { name: `setRole ${as} ${name}`, unorderedLog: true });

export const steps = [
  { ...call("models/list", "full"), before: saved(null), unorderedLog: true },
  ...Object.keys(PEOPLE).flatMap((as) => [
    { ...call("models/list", as, undefined, { name: `list ${as}` }), unorderedLog: true },
    { ...call("models/forRole", as, { role: "main" }, { name: `main ${as}` }), unorderedLog: true },
    {
      ...call("models/role", as, { role: "main" }, { name: `role ${as}` }),
      unorderedLog: true,
    },
  ]),
  {
    ...call("models/list", "late", undefined, { name: "list renewed" }),
    before: wait(300),
    unorderedLog: true,
  },
  { ...call("models/list", "late", undefined, { name: "list renewed again" }), unorderedLog: true },
  { ...call("models/list", "ended", undefined, { name: "list ended again" }), unorderedLog: true },
  set("a live one", "full", own("full", 0, "groq", "new-9")),
  set("a picked one", "full", own("full", 0, "groq", "new-11")),
  set("a gone one", "full", own("full", 0, "groq", "openai/gpt-oss-safeguard-20b")),
  set("one nobody lists", "full", own("full", 0, "groq", "new-12")),
  set("the other's", "other", own("other", 0, "groq", "only-here")),
  set("its own", "other", own("other", 1, "groq", "only-here")),
  set("without a list", "down", own("down", 0, "groq", "new-9")),
  set("an account's", "plus", own("plus", 0, "openai-codex", "gpt-new")),
  set(
    "an account's thinking",
    "plus",
    own("plus", 0, "openai-codex", "gpt-6-luna", { thinkingLevel: "max" }),
  ),
  set("not this account's", "both", own("both", 0, "openai-codex", "gpt-pro-only")),
  set("the other account's", "both", own("both", 1, "openai-codex", "gpt-pro-only")),
  call("models/media", "routed", {}, { name: "media" }),
  call("models/media", "routed", {}, { name: "media again" }),
  call(
    "models/setMedia",
    "routed",
    (world) => ({
      role: "video",
      credentialId: world.id("routed-connection-0"),
      modelId: "v/four",
    }),
    { name: "setMedia" },
  ),
  call(
    "models/setMedia",
    "routed",
    (world) => ({
      role: "video",
      credentialId: world.id("routed-connection-0"),
      modelId: "v/eight",
    }),
    { name: "setMedia too long" },
  ),
];

export const tables = ["user_model_role_choices", "user_model_credentials", "security_events"];

/** What was asked of providers for one of the two. */
export const requests = (world) => asked.filter((text) => text.includes(world.tag)).sort();
