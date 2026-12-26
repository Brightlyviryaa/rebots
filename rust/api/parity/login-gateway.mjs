// Stands in for the providers in front of members' password managers, as docs/external-credentials.md
// describes them. Each connection answers as the steps last told it to.
import { createCipheriv, createHash, createHmac, hkdfSync, randomBytes } from "node:crypto";

export const NAMES = ["gateway.example", "passwords.example"];
export const isGateway = (host) => NAMES.includes(host.split(":")[0]);

/** What is known of each connection, by its id. */
const connections = new Map();

const derived = (key, info, salt = "") => Buffer.from(hkdfSync("sha256", key, salt, info, 32));
const sign = (key, info, parts) =>
  createHmac("sha256", derived(key, info)).update(parts.join("\n")).digest("hex");
const sha256 = (text) => createHash("sha256").update(text).digest("hex");

/** Pairs a connection with the string that the member pastes at the provider. */
export function paste(pairing) {
  const [, id, user, key] = pairing.split(".");
  const known = connections.get(id) ?? { asked: [], act: "lists", items: [] };
  connections.set(id, { ...known, id, user, key: Buffer.from(key, "base64url") });
  return id;
}

/** What a connection does from now on. */
export function becomes(id, act, items) {
  const connection = connections.get(id);
  connection.act = act;
  if (items) connection.items = items;
}

/** How each request to a connection was signed. */
export const asked = (id) => connections.get(id)?.asked ?? [];

function sealed({ connection, nonce }, text, { of = "", key = connection.key } = {}) {
  const iv = randomBytes(12);
  const salt = Buffer.from(nonce, "base64url");
  const cipher = createCipheriv("aes-256-gcm", derived(key, "ecp1 enc", salt), iv);
  cipher.setAAD(Buffer.from(["catalog", connection.id, of, "", nonce].join("\n")));
  const whole = [iv, cipher.update(text), cipher.final(), cipher.getAuthTag()];
  return Buffer.concat(whole).toString("base64url");
}
function signed({ connection, nonce }, body, { key = connection.key, status = 200, ...more } = {}) {
  const sig = sign(key, "ecp1 res", ["res", nonce, String(status), sha256(body)]);
  return [status, body, { "x-ecp-sig": sig, ...more }];
}
function told(request, payload, more, how) {
  const { connection, nonce } = request;
  const answer = {
    ...{ v: 1, connectionId: connection.id, userId: connection.user, nonce, status: "ok" },
    ...{ payload, ...more },
  };
  return signed(request, JSON.stringify(answer), how);
}
const lists = (request, list, more) => told(request, sealed(request, JSON.stringify(list), more));
const own = ({ connection }) => ({ items: connection.items });
/** An answer that is right but for one thing. */
const wrong = (request, more, how) =>
  told(request, sealed(request, JSON.stringify(own(request))), more, how);
const refusal = (status, error) => (request) =>
  signed(request, JSON.stringify({ error }), { status });

const ACTS = {
  lists: (request) => lists(request, own(request)),
  late: (request) => {
    const [status, body, headers] = ACTS.lists(request);
    return [status, body, { ...headers, wait: "3600" }];
  },
  "takes logins": (request) => lists(request, { ...own(request), saves: true }),
  "takes none": (request) => lists(request, { ...own(request), saves: false }),
  "says more": (request) => lists(request, { ...own(request), more: 1 }),
  refuses: refusal(403, "not_available"),
  "knows nobody": refusal(401, "unauthorized"),
  "is busy": refusal(429, "rate_limited"),
  "is down": refusal(503, "unavailable"),
  "is lost": refusal(404, "not_found"),
  "is empty": () => [204, ""],
  "hangs up": () => [0],
  "points elsewhere": () => [302, "", { location: "https://passwords.example/v1/catalog" }],
  "is cut off": () => [200, "{", { "content-length": "4000" }],
  "is cut off while down": () => [503, "{", { "content-length": "4000" }],
  "does not sign": (request) => [200, ACTS.lists(request)[1]],
  "signs with another key": (request) => wrong(request, {}, { key: randomBytes(32) }),
  "signs in capitals": (request) => {
    const [status, body, headers] = ACTS.lists(request);
    return [status, body, { "x-ecp-sig": headers["x-ecp-sig"].toUpperCase() }];
  },
  "names another connection": (request) => wrong(request, { connectionId: "x" }),
  "names another member": (request) => wrong(request, { userId: "x" }),
  "answers another request": (request) => wrong(request, { nonce: "x" }),
  "is of another version": (request) => wrong(request, { v: 2 }),
  "has no version": (request) => wrong(request, { v: "1" }),
  "is not well": (request) => wrong(request, { status: "no" }),
  "sends nothing": (request) => told(request),
  "sends a number": (request) => told(request, 4),
  "sends too little": (request) => told(request, "AAAA"),
  "sends padding": (request) => told(request, `${sealed(request, JSON.stringify({ items: [] }))}=`),
  "seals for an item": (request) => lists(request, own(request), { of: "one" }),
  "seals with another key": (request) => lists(request, own(request), { key: randomBytes(32) }),
  "sends no JSON": (request) => signed(request, "<html>"),
  "sends null": (request) => signed(request, "null"),
  "lists no JSON": (request) => told(request, sealed(request, "{")),
  "lists a list": (request) => lists(request, []),
  "lists null": (request) => lists(request, null),
  "lists a number": (request) => lists(request, { items: 4 }),
  "lists too many": (request) => lists(request, { items: Array(501).fill(1) }),
  "lists the most": (request) => lists(request, { items: Array(500).fill(1) }),
  "is too long": (request) => lists(request, { items: [], rest: "x".repeat(50_000) }),
};

export function answer({ method, host, path, headers, body }) {
  const nonce = headers["x-ecp-nonce"];
  const connection = connections.get(headers["x-ecp-connection"]);
  if (!connection) return [401, { error: "unauthorized" }];
  const { "x-ecp-ts": at, "x-ecp-sig": sig } = headers;
  const parts = ["req", method, path, at, nonce, sha256(body)];
  const isTheirs = sig === sign(connection.key, "ecp1 req", parts);
  const isNow = Math.abs(Date.now() - Number(at)) < 60_000;
  const isNonce = Buffer.from(nonce, "base64url").length === 16;
  const { act } = connection;
  connection.asked.push([method, host, path, headers.accept, isTheirs, isNow, isNonce, act]);
  if (!isTheirs) return [401, { error: "unauthorized" }];
  return ACTS[act]({ connection, nonce });
}

/** The ways in which a provider answers wrongly, and those that are fine. */
export const WAYS = Object.keys(ACTS).filter((act) => !["lists", "late"].includes(act));
