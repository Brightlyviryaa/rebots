// Two copies of the same people, Spaces and content. One is used through the TypeScript API, the
// other through the Rust one, so each may change its own; the tag in every id is the difference.
import { spawnSync } from "node:child_process";
import { createHmac } from "node:crypto";
import { fileURLToPath } from "node:url";

export const AUTH_SECRET = "parity-auth-secret-0123456789abcdef";
export const ENCRYPTION_KEY = "parity-fixture-encryption-key-0123456789";
/** Where the `server` domain stands in for the updater. */
export const UPDATER = {
  port: 3953,
  url: "http://127.0.0.1:3953",
  token: "parity-updater-token-0123456789abcdef",
};
export const DAY = 86_400_000;
/** The run's one present, so both worlds are as old. */
export const NOW = Date.now();
export const ago = (days) => new Date(NOW - days * DAY);

export class World {
  constructor(tag, owner) {
    this.tag = tag;
    /** What tells the signals of this world: its tag, and topics that hide it. */
    this.marks = [tag];
    /** How many bots there are, so that each is newer than the one before. */
    this.bots = 0;
    /** The same for how often anyone joined a Space. */
    this.joins = 0;
    this.owner = owner;
    this.saved = {};
    this.known = new Map();
  }

  id(name) {
    return `${this.tag}-${name}`;
  }

  async insert(table, row) {
    const names = Object.keys(row);
    const values = names.map((name) => {
      const value = row[name];
      const json = value && typeof value === "object" && !(value instanceof Date);
      return json && !Array.isArray(value) ? JSON.stringify(value) : value;
    });
    const list = names.map((name) => `"${name}"`).join(", ");
    const marks = names.map((_, index) => `$${index + 1}`).join(", ");
    await this.owner.query(`INSERT INTO "${table}" (${list}) VALUES (${marks})`, values);
  }

  token(name) {
    const token = this.id(name);
    const signature = createHmac("sha256", AUTH_SECRET).update(token).digest("base64");
    return `${token}.${signature}`;
  }

  cookie(name) {
    return `better-auth.session_token=${encodeURIComponent(this.token(name))}`;
  }

  async person(name, extra = {}) {
    await this.insert("user", {
      id: this.id(name),
      name,
      email: `${this.id(name)}@example.com`,
      emailVerified: true,
      updatedAt: new Date(),
      ...extra,
    });
  }

  async session(name, person, organization, extra = {}) {
    await this.insert("session", {
      id: this.id(`session-${name}`),
      token: this.id(name),
      userId: this.id(person),
      activeOrganizationId: organization && this.id(organization),
      expiresAt: new Date(NOW + 7 * DAY - 60_000),
      updatedAt: new Date(),
      ...extra,
    });
  }

  async space(name, organization, members, extra = {}) {
    await this.insert("spaces", {
      id: this.id(name),
      organizationId: this.id(organization),
      name: `Space ${name}`,
      ...extra,
    });
    for (const person of members)
      await this.insert("space_members", {
        id: this.id(`${name}-${person}`),
        spaceId: this.id(name),
        organizationId: this.id(organization),
        userId: this.id(person),
        createdAt: new Date(NOW - DAY + this.joins++),
      });
  }

  bot(name, person, space = "home", extra = {}) {
    return this.insert("bots", {
      id: this.id(name),
      spaceId: this.id(space),
      userId: this.id(person),
      name: `Bot ${name}`,
      color: "#336699",
      createdAt: new Date(NOW - DAY + this.bots++),
      updatedAt: ago(1),
      ...extra,
    });
  }

  thread(name, bot, extra = {}) {
    return this.insert("threads", {
      id: this.id(name),
      spaceId: this.id("home"),
      botId: this.id(bot),
      userId: this.id("ann"),
      ...extra,
    });
  }

  /** Seals columns of rows that were inserted: `[["message", "greeting", ["blocks"]]]`. */
  seal(rows) {
    this.content(rows.map(([model, name, ...rest]) => [model, this.id(name), ...rest]));
  }

  /** A sealed column of every row in this world's Spaces, oldest first. */
  open(model, column) {
    // Neither the keys of stored JSON nor the people a message alerts have an order.
    const sorted = (key, value) => {
      if (key === "alertUserIds") return value.sort();
      if (!value || typeof value !== "object" || Array.isArray(value)) return value;
      return Object.fromEntries(Object.entries(value).sort(([one], [two]) => (one < two ? -1 : 1)));
    };
    const opened = JSON.parse(this.content([["open", model, column, this.tag]]), sorted);
    // One request can add several in the same millisecond.
    return opened.every((one) => typeof one === "string") ? opened.sort() : opened;
  }

  content(rows) {
    const script = fileURLToPath(new URL("seal.mjs", import.meta.url));
    const { status, stdout, stderr } = spawnSync("node", ["--import", "tsx", script], {
      input: JSON.stringify(rows),
      encoding: "utf8",
      env: { ...process.env, ENCRYPTION_KEY },
    });
    if (status !== 0) throw new Error(`the content could not be read or sealed: ${stderr}`);
    return stdout;
  }

  /** The person behind a session proved who they are, until a moment. */
  confirm(session, person, until, extra = {}) {
    const key = `identity-confirmed-${this.id(`session-${session}`)}`;
    return this.insert("verification", {
      id: `${key}-${until.getTime()}`,
      identifier: key,
      value: this.id(person),
      expiresAt: until,
      ...extra,
    });
  }

  /** A run in a bot's thread, with the task it does. */
  async run(name, bot, thread, person, extra = {}) {
    const of = {
      spaceId: extra.spaceId ?? this.id("home"),
      botId: this.id(bot),
      threadId: this.id(thread),
      userId: this.id(person),
      status: "completed",
      updatedAt: ago(1),
    };
    await this.insert("tasks", { id: this.id(`task-${name}`), prompt: "Hello", ...of });
    const task = { id: this.id(name), taskId: this.id(`task-${name}`), trigger: "user" };
    await this.insert("runs", { ...task, ...of, ...extra });
  }

  async organization(name, members) {
    await this.insert("organization", {
      id: this.id(name),
      name,
      slug: this.id(name),
      createdAt: ago(2),
    });
    for (const [person, role] of Object.entries(members))
      await this.insert("member", {
        id: this.id(`${name}-${person}`),
        organizationId: this.id(name),
        userId: this.id(person),
        role,
        createdAt: ago(2),
      });
  }

  /** What every domain starts from. */
  async seed() {
    for (const person of ["ann", "bob", "cat"]) await this.person(person);
    await this.person("gone", { deactivatedAt: new Date() });
    await this.person("phone", { email: `${this.id("phone")}@messaging.invalid` });
    await this.organization("org", {
      ann: "owner",
      bob: "member",
      gone: "member",
      phone: "member",
    });
    await this.organization("other", { cat: "owner", ann: "guest" });
    await this.space("home", "org", ["ann", "bob", "gone", "phone"], { isDefault: true });
    await this.space("paused", "org", ["ann"], { pausedAt: new Date() });
    await this.space("away", "other", ["cat", "ann"], { isDefault: true });
    await this.space("private", "other", ["cat"]);
    await this.session("ann", "ann", "org");
    await this.session("bob", "bob", "org");
    await this.session("cat", "cat", "other");
    await this.session("gone", "gone", "org");
    await this.session("phone", "phone", "org");
    await this.session("unpinned", "ann", null);
    await this.session("elsewhere", "bob", "other");
    await this.session("old", "ann", "org", { expiresAt: ago(-5) });
    await this.session("brief", "ann", "org", { expiresAt: ago(-5) });
    await this.session("expired", "ann", "org", { expiresAt: ago(1) });
  }

  /**
   * The same text in both worlds: ids and moments of this run get names. Rows come in no order, so
   * an id first seen in one gets none of its own.
   */
  plain(text, naming = true) {
    const named = (value, kind) => {
      if (!this.known.has(value) && !naming) return `<new ${kind}>`;
      if (!this.known.has(value)) this.known.set(value, `<${kind} ${this.known.size}>`);
      return this.known.get(value);
    };
    return text
      .replace(/\beyJ[\w-]{20,}/g, (cursor) => Buffer.from(cursor, "base64url").toString())
      .replace(/(?<=\bcode_challenge=)[\w-]+/g, "<challenge>")
      .replace(/(?<="sessionToken":")[\w-]+/g, "<sealed>")
      .replace(/(?<=integration-)[0-9a-f]{8}(?![0-9a-f-])/g, "<new>")
      .replaceAll(this.tag, "world")
      .replace(/\bc[a-z0-9]{24}\b/g, (id) => named(id, "id"))
      .replace(/\b([0-9a-f]{24}|[0-9a-f]{32})\b/g, (id) => named(id, "id"))
      .replace(/\b[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\b/g, (id) =>
        named(id, "id"),
      )
      .replace(/(?<=\/invite\/|\/p\/([a-z0-9-]*-)?|\brkpa_)[\w-]{43}(?![\w-])/g, "<token>")
      .replace(/\b[0-9a-f]{64}\b/g, (hash) => named(hash, "hash"))
      .replace(/(?<="secret":")[\w-]{43}(?=")/g, "<secret>")
      .replace(/\brkz_[A-Za-z]{64}\b/g, "<key>")
      .replace(/\brkz_[A-Za-z]{2}\b/g, "<start of a key>")
      .replace(/\b(?=\w*[A-Z])[A-Za-z0-9]{32}\b/g, (id) => named(id, "id"))
      .replace(/\b20\d\d-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z?/g, (at) => {
        const moment = Date.parse(at.endsWith("Z") ? at : `${at}Z`);
        // Counted from the start, so both sides show a time alike however long the run took.
        if (moment > NOW - 120_000 && moment < Date.now() + 120_000) return "<now>";
        const week = moment - 7 * DAY;
        return week >= NOW && week <= Date.now() ? "<in a week>" : at;
      });
  }
}
