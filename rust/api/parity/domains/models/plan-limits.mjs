// How much of their model subscriptions members used. Run by name, as both APIs then reach only the
// providers that providers.mjs stands in for.
import { asked, token } from "../../providers.mjs";
import { DAY } from "../../world.mjs";
import { call, connect, key, oauth, saved } from "./models.mjs";

const later = Date.now() + 9 * DAY;
/** A ChatGPT sign-in whose plan answers so, and a Claude one. */
const chatgpt = (word, { expired, refresh = word, ...settings } = {}, more = {}) => [
  (tag) => {
    const account = `${tag}-account-${word}`;
    const credential = {
      access: token(word, account),
      refresh: `${account}|-${refresh}`,
      expires: expired ? 5 : later,
      accountId: account,
    };
    return ["openai-codex", oauth(settings, credential), more];
  },
];
const claude = (word, { expired, refresh = word, ...settings } = {}, more = {}) => [
  (tag) => {
    const credential = {
      access: `sk-ant-${tag}-${word}`,
      refresh: `${tag}-${refresh}`,
      expires: expired ? 5 : later,
    };
    return ["anthropic", oauth(settings, credential), more];
  },
];
const CHATGPT = ["plain", "same", "fuller", "month", "after", "far", "zero", "odd", "minus"];
const BROKEN = ["list", "none", "null", "blank", "html", "huge", "refused", "moved"];
const CLAUDE = ["plain", "week", "odd", "text", "times", "array", "none", "refused"];
const PEOPLE = {
  chats: [...CHATGPT, ...BROKEN].flatMap((word) => chatgpt(word)),
  claudes: CLAUDE.flatMap((word) => claude(word)),
  mixed: [
    ...claude("plain", {}, { label: "Mine", connected: 3 }),
    ...chatgpt("plain", {}, { label: "Work", connected: 9 }),
    () => ["anthropic", key({}), {}],
    () => ["openai", "sk-plain", {}],
    ...chatgpt("month", { reconnectRequired: true }),
    () => ["openai-codex", false, {}],
    () => ["openai-codex", null, {}],
  ],
  late: [
    ...claude("plain", { expired: true, signInExpiresAt: later, maxTokens: 9 }),
    ...chatgpt("plain", { expired: true }),
  ],
  ended: [
    ...claude("plain", { expired: true, refresh: "ended" }),
    ...claude("week", { expired: true, refresh: "down" }),
    ...chatgpt("plain", { expired: true, refresh: "ended" }),
  ],
  flaky: [...chatgpt("flaky"), ...chatgpt("lost")],
  nobody: [],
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
}

const wait = (ms) => () => new Promise((resolve) => setTimeout(resolve, ms));
const limits = (as, input, name, extra) => ({
  ...call("usage/limits", as, input, { name: `limits ${as} ${name}`, ...extra }),
  unorderedLog: true,
});
const ALL = { includeUnavailable: true };
const one = (person, index) => (world) => ({
  ...ALL,
  refresh: true,
  credentialId: world.id(`${person}-connection-${index}`),
});

export const steps = [
  limits("nobody", undefined, "none", { before: saved(null) }),
  ...["chats", "claudes", "mixed"].flatMap((as) => [
    limits(as, undefined, "first"),
    limits(as, ALL, "kept"),
    limits(as, { ...ALL, refresh: true }, "too soon"),
  ]),
  ...["late", "ended"].flatMap((as) => [
    limits(as, ALL, "expired", { goesOn: 500 }),
    limits(as, ALL, "renewed", { goesOn: 500 }),
    limits(as, {}, "readable", { goesOn: 500 }),
  ]),
  limits("flaky", ALL, "good"),
  limits("flaky", { ...ALL, refresh: true }, "too soon"),
  limits("flaky", ALL, "still good", { before: wait(15_500) }),
  limits("flaky", one("flaky", 0), "one anew"),
  limits("flaky", { refresh: true }, "all anew"),
  limits("flaky", ALL, "after failures"),
  limits("flaky", { credentialId: "" }, "no id"),
  limits("flaky", { refresh: "yes" }, "no flag"),
  limits(undefined, undefined, "signed out"),
];

export const tables = ["user_model_credentials", "security_events"];

/** What was asked of providers for one of the two. */
export const requests = (world) => asked.filter((text) => text.includes(world.tag)).sort();
