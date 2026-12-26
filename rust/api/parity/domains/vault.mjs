import {
  createCipheriv,
  createDecipheriv,
  createHash,
  hkdfSync,
  randomBytes,
  scryptSync,
} from "node:crypto";
import { ago, ENCRYPTION_KEY } from "../world.mjs";

function gcm(key, text, bound) {
  const iv = randomBytes(12);
  const cipher = createCipheriv("aes-256-gcm", key, iv);
  if (bound) cipher.setAAD(Buffer.from(bound));
  const sealed = Buffer.concat([cipher.update(text), cipher.final()]);
  return { iv, sealed, tag: cipher.getAuthTag() };
}
/** As the secret store writes a value. */
export function stored(text, id) {
  const salt = randomBytes(16);
  const key = scryptSync(ENCRYPTION_KEY, salt, 32, { N: 16384, r: 8, p: 1 });
  const { iv, sealed, tag } = gcm(key, text, id);
  return `v2:${Buffer.concat([salt, iv, tag, sealed]).toString("base64")}`;
}
/** What such a value holds. */
export function opened(stored, id) {
  const whole = Buffer.from(stored.slice("v2:".length), "base64");
  const [salt, iv, tag] = [whole.subarray(0, 16), whole.subarray(16, 28), whole.subarray(28, 44)];
  const key = scryptSync(ENCRYPTION_KEY, salt, 32, { N: 16384, r: 8, p: 1 });
  const cipher = createDecipheriv("aes-256-gcm", key, iv).setAAD(Buffer.from(id)).setAuthTag(tag);
  return Buffer.concat([cipher.update(whole.subarray(44)), cipher.final()]).toString();
}
/** As it once did. */
export function first(text) {
  const { iv, sealed, tag } = gcm(createHash("sha256").update(ENCRYPTION_KEY).digest(), text);
  return Buffer.concat([iv, tag, sealed]).toString("base64");
}
const whole = ({ iv, sealed, tag }) => Buffer.concat([iv, sealed, tag]).toString("base64url");
/** A vault's own key, and what seals an item's value under it. */
async function key(world, name, scope) {
  const id = world.id(`vault-key-${name}`);
  const data = randomBytes(32);
  const master = hkdfSync("sha256", ENCRYPTION_KEY, "rakazo", "rakazo/content-master-key/v1", 32);
  await world.insert("space_keys", {
    id,
    spaceId: scope,
    version: 1,
    masterKeyId: "env",
    wrappedKey: whole(gcm(Buffer.from(master), data, `rakazo/space-key/v1\0${scope}\0${1}`)),
  });
  return (text, row, owner) =>
    `rkz1:${id}:${whole(gcm(data, text, ["rakazo/content/v1", "vault_credentials", "ciphertext", row, owner, scope].join("\0")))}`;
}

const KEY = "JBSWY3DPEHPK3PXP";
const field = (label, value, hidden = false) => ({ label, value, hidden });
const login = (name, password, extra) =>
  JSON.stringify({ fields: [field("Email", name), field("Password", password, true)], ...extra });
const CARD = { number: "4242424242424242", expMonth: 8, expYear: 2031 };
const LOGIN = { type: "login" };
const site = (name) => `https://${name}.example`;

export async function seed(world) {
  for (const [session, person] of [
    ["ann-away", "ann"],
    ["dee", "dee"],
    ["eve", "eve"],
    ["fay", "fay"],
  ]) {
    if (person !== "ann") await world.person(person);
    if (person !== "ann") {
      await world.organization(`org-${person}`, { [person]: "owner" });
      await world.space(`space-${person}`, `org-${person}`, [person], { isDefault: true });
    }
    await world.session(session, person, person === "ann" ? "other" : `org-${person}`);
  }
  await world.space("second", "org", ["ann"]);
  await world.space("own", "org", ["ann", "bob"]);
  await world.space("deleting", "org", ["ann"], { deletingAt: new Date() });
  await world.owner.query(
    `UPDATE "space_members" SET "role" = 'owner' WHERE "userId" = $1 AND "organizationId" = $2`,
    [world.id("ann"), world.id("org")],
  );
  await world.insert("space_setting_overrides", {
    spaceId: world.id("own"),
    userId: world.id("ann"),
    setting: "credentials",
  });
  const bot = (name, person, space, extra) => world.bot(`vault-${name}`, person, space, extra);
  await bot("one", "ann", "home", { position: 2, createdAt: ago(3) });
  await bot("two", "bob", "home", { position: 1, createdAt: ago(2) });
  await bot("pinned", "ann", "home", { pinned: true, avatarSet: "birds", createdAt: ago(1) });
  await bot("archived", "ann", "home", { archivedAt: new Date(), avatarSet: "odd" });
  await bot("second", "ann", "second");
  await bot("own", "ann", "own");
  await bot("deleting", "ann", "deleting");
  await bot("private", "bob", "home", { conversationMode: "private" });
  await bot("mine", "ann", "home", { conversationMode: "private" });
  await bot("selected", "bob", "home", { access: "selected" });

  const item = async (name, value, { person = "ann", space, seal = stored, ...extra } = {}) => {
    const id = world.id(`vault-item-${space ?? "account"}-${name}`);
    await world.insert("vault_credentials", {
      id,
      userId: world.id(person),
      spaceId: space ? world.id(space) : null,
      name,
      origin: site(name),
      auth: LOGIN,
      ciphertext: value === null ? "" : seal(value, id, world.id(person)),
      createdAt: ago(5),
      updatedAt: ago(4),
      ...extra,
    });
    return id;
  };
  const account = await key(world, "account", `user:${world.id("dee")}`);
  const space = await key(world, "space", `vault:${world.id("own")}`);
  await item("plain", login("me@a.example", "p"), { alsoOn: [site("also"), site("moved")] });
  await item("keyed", login("k", "p", { otp: KEY }), { codesStoppedAt: ago(1), note: "For work" });
  await item("legacy", JSON.stringify({ username: " u ", password: "p", otp: 1 }), { seal: first });
  await item("hidden", JSON.stringify({ fields: [field("Pin", "1", true)] }), { policy: "ask" });
  await item("provider", JSON.stringify({ external: { v: 1 } }), { policy: "odd" });
  await item("broken", null, { ciphertext: "v2:broken", origin: "https://www.broken.example:81" });
  await item("moved", "{}", { seal: (text) => stored(text, "another") });
  await item("not-json", "{", {});
  await item("lost-key", null, { ciphertext: "rkz1:gone:AAAA" });
  await item("no-key", null, { ciphertext: "rkz1:AAAA" });
  await item("wrong-key", login("w", "p"), { seal: space });
  await item("Old Name", login("o", "p"), { origin: "http://old.example" });
  await item("odd-auth", "x", { auth: { type: "later" }, origin: "not a site" });
  await item("extra-auth", login("x", "p"), { auth: { type: "login", more: true } });
  await item("card", JSON.stringify({ ...CARD, name: "A", billing: "home" }), {
    origin: "",
    auth: { type: "card" },
    policy: "off",
  });
  await item("titled", JSON.stringify({ ...CARD, number: "378282246310005" }), {
    origin: "",
    auth: { type: "card" },
    title: "Work card",
  });
  await item("home", JSON.stringify({ name: "Ann", city: "Oslo" }), {
    origin: "",
    auth: { type: "contact" },
  });
  await item("nameless", JSON.stringify({ city: "Oslo" }), {
    origin: "",
    auth: { type: "contact" },
  });
  await item("setup-key", "value", { origin: "", auth: { type: "command" } });
  await item("_early", "value", { origin: "", auth: { type: "command" } });
  await item("path", "value", { origin: "", auth: { type: "command" } });
  await item("9lives", "value", { origin: "", auth: { type: "command" } });
  await item("api", "token", { auth: { type: "header", name: "X-Api-Key" } });
  await item("in-space", login("s", "p"), { space: "own", seal: space });
  await item("in-space-old", login("s2", "p"), { space: "own" });
  await item("dee-one", login("d", "p", { otp: KEY }), { person: "dee", seal: account });
  await item("dee-other-row", login("d", "p"), {
    person: "dee",
    seal: (text, _, owner) => account(text, "another", owner),
  });
  for (const table of ["vault_credential_limits", "vault_credential_bots"]) {
    const about = (id, itemName, space, bot) =>
      world.insert(table, {
        id: world.id(`vault-${table}-${id}`),
        credentialId: world.id(`vault-item-account-${itemName}`),
        userId: world.id("ann"),
        spaceId: world.id(space),
        ...(table.endsWith("bots") ? { botId: world.id(`vault-${bot}`) } : {}),
      });
    await about("keyed", "keyed", "home", "one");
    await about("both", "legacy", "second", "second");
    // A choice without its limit, which is none.
    if (table.endsWith("bots")) await about("left", "plain", "home", "one");
  }
  const used = (name, at, extra = {}) =>
    world.insert("audit_events", {
      id: world.id(`vault-use-${name}`),
      organizationId: world.id("org"),
      spaceId: world.id("home"),
      actorType: "bot",
      actorId: world.id("vault-one"),
      actorLabel: "One",
      action: "credential.used",
      targetType: "vault_credential",
      targetId: world.id("vault-item-account-plain"),
      targetLabel: "plain",
      outcome: "success",
      metadata: { site: site("plain") },
      createdAt: ago(at),
      ...extra,
    });
  await world.thread("vault-chat", "vault-one");
  await world.bot("vault-theirs-bot", "bob");
  await world.thread("vault-theirs", "vault-theirs-bot", { userId: world.id("bob") });
  await world.insert("chat_groups", {
    id: world.id("vault-group"),
    spaceId: world.id("home"),
    userId: world.id("ann"),
    name: "The group",
    updatedAt: ago(1),
  });
  await world.insert("threads", {
    id: world.id("vault-group-chat"),
    spaceId: world.id("home"),
    groupId: world.id("vault-group"),
    userId: world.id("ann"),
  });
  const nameless = { targetLabel: null, organizationId: world.id("other") };
  await used("one", 1, { threadId: world.id("vault-chat") });
  await used("one-twin", 1, { threadId: world.id("vault-chat"), ...nameless });
  await used("one-twin-more", 1, { threadId: world.id("vault-chat"), ...nameless });
  await used("two", 2, { threadId: world.id("vault-theirs"), metadata: { site: 1 } });
  await used("three", 3, { threadId: world.id("vault-group-chat"), actorLabel: null });
  await used("four", 4, { ...nameless, metadata: {} });
  await used("other-action", 1, { action: "credential.revealed" });
  for (let index = 0; index < 30; index += 1) await used(`many-${index}`, 10 + index);

  for (let index = 0; index < 999; index += 1)
    await item(`many-${index}`, null, {
      person: "eve",
      ciphertext: "v2:",
      origin: "",
      auth: { type: "command" },
    });
}

const at = (call, as, input, extra) => ({
  call,
  as,
  input,
  name: `${call} ${as} ${JSON.stringify(input?.destination ?? input ?? "").slice(0, 80)}`,
  ...(call === "vault/list" ? { unorderedLog: true } : {}),
  ...extra,
});
const inSpace = (space) => ({ headers: (world) => ({ "x-rakazo-space-id": world.id(space) }) });
const own = inSpace("own");
const put = (destination, value, more = {}, extra = {}) =>
  at("vault/put", "ann", { destination, value, ...more }, extra);
const saved = (name, value, more, extra) =>
  put({ name, origin: site(name), auth: LOGIN }, value, more, extra);
const bots =
  (...names) =>
  (world) =>
    names.map((name) => world.id(`vault-${name}`));
/** An item whose bots are named by the world. */
const chosen = (name, more, names, extra) => ({
  ...saved(name, undefined, {}, extra),
  // Neither reads the chosen bots in an order.
  unordered: true,
  name: `vault/put ${name} ${JSON.stringify(more)} ${names}`,
  input: (world) => ({
    destination: { name, origin: site(name), auth: LOGIN },
    ...more,
    ...(names ? { botIds: bots(...names)(world) } : {}),
  }),
});
const about = (call, as, bot, more, extra) => ({
  call,
  as,
  name: `${call} ${as} ${bot} ${JSON.stringify(more ?? "")}`.slice(0, 100),
  input: (world) => ({ botId: world.id(`vault-${bot}`), ...more }),
  ...extra,
});
const reveal = (name, extra) => at("vault/reveal", "ann", { name, ...extra });
const row = (title, origin, username, password) => ({ title, origin, username, password });

export const steps = [
  at("vault/list", "ann"),
  at("vault/list", "ann", {}),
  at("vault/list", "ann", { scope: "account", everySpace: true }),
  at("vault/list", "ann", { scope: "space" }),
  at("vault/list", "ann", {}, own),
  at("vault/list", "ann", { everySpace: true }, own),
  at("vault/list", "ann", { scope: "account" }, own),
  at("vault/list", "bob", {}),
  at("vault/list", "dee", {}),
  at("vault/list", "ann-away", {}),
  at("vault/bots", "ann"),
  at("vault/bots", "dee"),
  at("vault/bots", "cat"),

  // Reading a value.
  { ...reveal("plain"), name: "vault/reveal unconfirmed" },
  {
    ...reveal("plain"),
    name: "vault/reveal once confirmed",
    before: (world) => world.confirm("ann", "ann", ago(-1)),
  },
  ...[
    ...["keyed", "legacy", "hidden", "provider", "broken", "moved", "lost-key"],
    ...["no-key", "wrong-key", "Old Name", "odd-auth", "card", "home", "setup-key", "api", "gone"],
  ].map((name) => reveal(name)),
  reveal("in-space", { scope: "space" }),
  { ...reveal("in-space"), ...own, name: "vault/reveal in its Space" },
  { ...reveal("plain", { scope: "account" }), ...own, name: "vault/reveal account elsewhere" },
  {
    ...at("vault/reveal", "dee", { name: "dee-one" }),
    before: (world) => world.confirm("dee", "dee", ago(-1)),
  },
  at("vault/reveal", "dee", { name: "dee-other-row" }),

  // Uses.
  at("vault/activity", "ann", { name: "plain" }),
  at("vault/activity", "ann", { name: "keyed" }),
  at("vault/activity", "ann", { name: "gone" }),
  at("vault/activity", "bob", { name: "plain" }),

  // Labels alone.
  put({ origin: site("new"), auth: LOGIN }, undefined),
  saved("gone", undefined, { title: "T" }),
  saved("plain", undefined, {}),
  saved("plain", undefined, { title: " A \u202etitle ", note: "  N " }),
  saved("plain", undefined, { title: "", policy: "ask" }),
  saved("plain", undefined, { scope: "space", title: "x" }),
  saved("plain", undefined, {
    alsoOn: ["https://b.example/x?y", " https://b.example ", site("plain")],
  }),
  saved("plain", undefined, { alsoOn: ["http://b.example"] }),
  saved("plain", undefined, { alsoOn: ["https://u:p@b.example"] }),
  saved("plain", undefined, { alsoOn: ["https://*.b.example"] }),
  saved("plain", undefined, { alsoOn: ["https://169.254.169.254"] }),
  saved("plain", undefined, { alsoOn: ["nothing"] }),
  saved("plain", undefined, { alsoOn: [] }),
  put({ name: "home", auth: { type: "contact" } }, undefined, { policy: "off" }),
  put({ name: "home", auth: { type: "contact" } }, undefined, { alsoOn: ["https://b.example"] }),
  put({ name: "home", auth: { type: "contact" } }, undefined, { alsoOn: [] }),
  put({ name: "card", auth: { type: "card" } }, undefined, { policy: "ask" }),
  put({ name: "card", auth: { type: "card" } }, undefined, { policy: "allow" }),
  put({ name: "odd-auth", auth: { type: "card" } }, undefined, { policy: "off", note: "n" }),
  saved("in-space", undefined, { scope: "space", note: "s" }, own),
  saved("in-space", undefined, { note: "t" }, own),

  // Bots.
  chosen("plain", {}, ["one", "archived", "one"]),
  chosen("plain", {}, ["two"]),
  chosen("plain", { allBots: false }),
  chosen("plain", { allBots: true }),
  chosen("plain", { allBots: false }),
  chosen("plain", {}, []),
  chosen("plain", { allBots: true }, ["one"]),
  chosen("plain", {}, ["second"]),
  chosen("plain", {}, ["one", "missing"]),
  chosen("plain", { scope: "account" }, ["own"], own),
  chosen("in-space", {}, ["own"], own),
  chosen("in-space", { everySpace: true }, ["own"], own),
  chosen("plain", { everySpace: true }, [
    "one",
    "two",
    "pinned",
    "private",
    "selected",
    "theirs-bot",
    "second",
  ]),
  chosen("plain", { everySpace: true }, ["one", "second"]),
  at("vault/list", "ann", { everySpace: true }),
  chosen("plain", { everySpace: true, allBots: false }),
  chosen("plain", { everySpace: true }, ["own"]),
  chosen("plain", { everySpace: true, allBots: true }, ["one"]),
  chosen("legacy", { everySpace: true, allBots: false }),

  // Values.
  put({ origin: "https://www.shop.example/login?a=b", auth: LOGIN }, login("a", "b")),
  put({ origin: "https://shop.example", auth: LOGIN }, login("c", "d"), { title: "Shop 9 É!" }),
  put({ origin: "https://shop.example", auth: LOGIN }, login("c", "d"), { title: "Shop 9 É!" }),
  put({ origin: "https://shop.example", auth: LOGIN }, login("c", "d"), { title: "Shop 9 É!" }),
  put({ origin: "https://shop.example", auth: LOGIN }, login("c", "d"), { title: "123 日本" }),
  put({ origin: "https://shop.example", auth: LOGIN }, login("c", "d"), {
    title: "ab ".repeat(26),
  }),
  put({ origin: "https://u:p@shop.example", auth: LOGIN }, login("c", "d")),
  put({ origin: "http://shop.example", auth: LOGIN }, login("c", "d")),
  put({ origin: "ftp://shop.example", auth: LOGIN }, login("c", "d")),
  put({ origin: "https://metadata.google.internal", auth: LOGIN }, login("c", "d")),
  put({ origin: "http://192.168.1.4:80", auth: { type: "bearer" } }, "token"),
  put({ auth: LOGIN }, login("c", "d")),
  put({ auth: { type: "card" } }, JSON.stringify(CARD)),
  put(
    { auth: { type: "card" } },
    JSON.stringify({ ...CARD, number: "5555 5555-5555 4444", cvc: " 123 " }),
  ),
  put({ auth: { type: "card" } }, JSON.stringify({ ...CARD, number: "4242424242424241" })),
  put({ auth: { type: "card" } }, "not json", { title: "Card" }),
  put({ auth: { type: "contact" } }, JSON.stringify({ name: " Bo ", email: "" })),
  put({ auth: { type: "contact" } }, JSON.stringify({ city: "Rome" })),
  put({ auth: { type: "contact" } }, JSON.stringify({ name: " " })),
  put({ auth: { type: "contact" } }, JSON.stringify({ odd: "x" }), { title: "c" }),
  put({ origin: "https://x.example", auth: { type: "card" } }, JSON.stringify(CARD)),
  put({ name: "command", auth: { type: "command" } }, "a\nb"),
  put({ name: "nul", auth: { type: "command" } }, "a\0b"),
  put({ name: "ld_preload", auth: { type: "command" } }, "x"),
  put({ name: "setup_key", auth: { type: "command" } }, "x"),
  put({ name: "setup-key", auth: { type: "command" } }, "y"),
  put({ auth: { type: "command" } }, "x", { title: "Path" }),
  ...["ok", " lead", "trail ", "trail\t", "a\rb", "é", "日", "\u0001", "a\0"].flatMap((value) =>
    [{ type: "bearer" }, { type: "header", name: "X-Key" }, { type: "basic", username: "ü" }].map(
      (auth, index) => put({ name: `sent-${index}`, origin: site("sent"), auth }, value),
    ),
  ),
  saved("plain", login("me", "new")),
  saved("plain", JSON.stringify({ username: "old", password: "way" }), { note: "again" }),
  saved("plain", JSON.stringify({ fields: [] })),
  saved("plain", JSON.stringify({ fields: [field("A", "x"), field(" a ", "y")] })),
  saved("plain", JSON.stringify({ fields: [field("A", "  ")] })),
  saved("plain", login("a", "b", { otp: "short" })),
  saved("plain", login("a", "b", { external: 1 })),
  saved("plain", "null"),
  saved("plain", "x"),
  saved(
    "plain",
    JSON.stringify({ fields: [field("A", '"'.repeat(4096)), field("B", '"'.repeat(4096))] }),
  ),
  saved("keyed", login("k", "other")),
  { ...reveal("keyed"), crossed: true, name: "the key stays" },
  saved("keyed", login("k", "third", { otp: `otpauth://totp/x?secret=${KEY}` })),
  { ...reveal("keyed"), crossed: true, name: "the key is replaced" },
  saved("keyed", login("k", "fourth", { otp: "" })),
  { ...reveal("keyed"), crossed: true, name: "the key is gone" },
  saved("legacy", login("l", "p")),
  saved("provider", login("l", "p")),
  saved("broken", login("l", "p")),
  put({ name: "broken", origin: "https://www.broken.example:81", auth: LOGIN }, login("l", "p")),
  saved("lost-key", login("l", "p")),
  saved("wrong-key", login("l", "p")),
  saved("not-json", login("l", "p")),
  saved("extra-auth", login("l", "p")),
  put({ name: "plain", origin: site("elsewhere"), auth: LOGIN }, login("a", "b")),
  put({ name: "plain", origin: site("plain"), auth: { type: "bearer" } }, "a"),
  put({ name: "odd-auth", origin: site("plain"), auth: { type: "bearer" } }, "a"),
  saved("fresh", login("a", "b"), { policy: "ask", alsoOn: ["https://z.example"], allBots: false }),
  saved("fresh", login("a", "b"), { policy: "off", alsoOn: [] }),
  saved("space-new", login("a", "b"), { scope: "space" }),
  saved("space-new", login("a", "b"), { scope: "space" }, own),
  saved("in-space", login("a", "b"), {}, own),
  { ...reveal("in-space"), ...own, crossed: true, name: "a value under a Space's key" },
  {
    ...at("vault/put", "dee", {
      destination: { name: "dee-one", origin: site("dee-one"), auth: LOGIN },
      value: login("n", "p"),
    }),
  },
  {
    ...at("vault/reveal", "dee", { name: "dee-one" }),
    crossed: true,
    name: "a value under a member's key",
  },
  at("vault/list", "dee", {}),
  ...["last", "too-many"].map((name) =>
    at("vault/put", "eve", { destination: { name, auth: { type: "command" } }, value: "x" }),
  ),

  // An export.
  at("vault/import", "ann", {
    rows: [
      row("Mine", "https://import.example/login", " me ", "p"),
      row("", "import.example", "me", "other"),
      row("", "import.example", "", " "),
      row("", "www.import.example.", "", "p"),
      row("", "http://import.example", "a", "p"),
      row("", "", "a", "p"),
      row("No", "https://import.example", "a", ""),
      row("", "3.14", "a", "p"),
      row("Host", "nowhere, http://a.example\nb.example:8443/x", "a", "p"),
      row("Meta", "https://169.254.169.254", "a", "p"),
      row("Long", "https://long.example", '"'.repeat(4096), '"'.repeat(4096)),
      row("Also", "https://z.example", "a", "p"),
      row("Kept", "https://keyed.example", "K", "p"),
      row("Kept", "https://keyed.example", "k", "p"),
      row("Unread", "https://no-key.example", "k", "p"),
    ],
  }),
  at("vault/import", "ann", { scope: "space", rows: [row("", "a.example", "a", "p")] }),
  at("vault/import", "ann", { rows: [row("", "a.example", "a", "p")] }, own),
  at("vault/import", "ann", { scope: "account", rows: [row("", "a.example", "a", "p")] }, own),
  at("vault/import", "eve", {
    rows: [row("", "a.example", "a", "p"), row("", "b.example", "a", "p")],
  }),
  at("vault/import", "ann", { rows: [] }),
  at("vault/list", "ann", {}),
  at("vault/list", "ann", {}, own),

  // Through a bot.
  about("botSecrets/list", "ann", "one"),
  about("botSecrets/list", "bob", "private"),
  about("botSecrets/list", "ann", "missing"),
  about("botSecrets/list", "ann", "archived"),
  ...[
    ["ann", "one"],
    ["bob", "one"],
    ["bob", "selected"],
    ["ann", "private"],
    ["bob", "mine"],
  ].flatMap(([as, bot]) => [
    about("botSecrets/put", as, bot, {
      destination: { name: "by-bot", origin: "https://by.example/x", auth: { type: "bearer" } },
      value: "token",
    }),
    about("botSecrets/remove", as, bot, { name: "by-bot" }),
    about("botSecrets/remove", as, bot, { name: "by-bot" }),
  ]),

  // Logins of a provider, on a server that names none.
  ...[
    ["status"],
    ["logins", {}],
    ["connect", { label: "a", origin: "https://a.example" }],
    ["createPairing", { connectionId: "a" }],
    ["sync", { connectionId: "a" }],
    ["disconnect", { connectionId: "a" }],
    ["saveLogin", { name: "provider", title: "x" }],
  ].map(([name, input]) => at(`credentialProviders/${name}`, "ann", input)),

  // As Space variables.
  at("agentSecrets/list", "ann"),
  at("agentSecrets/list", "ann", undefined, own),
  at("agentSecrets/list", "bob"),
  at("agentSecrets/put", "ann", { name: "SETUP_KEY", value: "v" }),
  at("agentSecrets/put", "ann", { name: "NEW_ONE", value: "v" }),
  at("agentSecrets/put", "ann", { name: "NEW_ONE", value: "w" }),
  at("agentSecrets/put", "ann", { name: "_EARLY", value: "v" }),
  at("agentSecrets/put", "ann", { name: "_OTHER", value: "v" }),
  at("agentSecrets/put", "ann", { name: "PATH", value: "v" }),
  at("agentSecrets/put", "ann", { name: "NODE_OPTIONS", value: "v" }),
  at("agentSecrets/put", "ann", { name: "PLAIN", value: "v" }),
  at("agentSecrets/put", "ann", { name: "OWN_ONE", value: "v" }, own),
  at("agentSecrets/put", "bob", { name: "NEW_ONE", value: "v" }),
  at("agentSecrets/list", "ann"),
  at("agentSecrets/remove", "ann", { id: "new_one" }),
  at("agentSecrets/remove", "ann", { id: "new_one" }),
  at("agentSecrets/remove", "ann", { id: "plain" }),
  at("agentSecrets/remove", "bob", { id: "plain" }),

  ...["plain", "keyed", "gone"].map((name) => at("vault/remove", "ann", { name })),
  at("vault/remove", "ann", { name: "in-space", scope: "space" }),
  at("vault/remove", "ann", { name: "in-space" }, own),
  at("vault/remove", "ann", { name: "a", scope: "account" }, own),
  at("vault/remove", "bob", { name: "home" }),
];

export const tables = [
  "vault_credentials",
  "vault_credential_limits",
  "vault_credential_bots",
  "security_events",
  "audit_events",
];
