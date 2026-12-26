import { createServer } from "node:http";
import { createServer as createSecureServer } from "node:https";
import { gzipSync } from "node:zlib";

// Tool servers, good and bad, behind one address: `/<side>/<scenario>`. Each side gets its own
// state, so that both can be asked at once.

export const TOOL = { name: "add", inputSchema: { type: "object" } };
const WELCOME = {
  protocolVersion: "2025-06-18",
  capabilities: { tools: {} },
  serverInfo: { name: "fake", version: "1" },
};

export const said = (id, result) => ({ jsonrpc: "2.0", id, result });
export const failed = (id, code, message, data) => ({
  jsonrpc: "2.0",
  id,
  error: { code, message, ...(data && { data }) },
});
export const event = (data, { id, name, retry } = {}) =>
  `${id === undefined ? "" : `id: ${id}\n`}${name ? `event: ${name}\n` : ""}${
    retry === undefined ? "" : `retry: ${retry}\n`
  }data: ${typeof data === "string" ? data : JSON.stringify(data)}\n\n`;

const JSON_TYPE = { "content-type": "application/json" };
export const EVENTS = { "content-type": "text/event-stream" };

/** What a request is answered with: its status, headers and body, and whether it stays open. */
export const json = (body, headers = {}, status = 200) => ({
  status,
  headers: { ...JSON_TYPE, ...headers },
  body: typeof body === "string" ? body : JSON.stringify(body),
});
export const text = (status, body = "", headers = {}) => ({ status, headers, body });
export const events = (...parts) => ({ status: 200, headers: EVENTS, body: parts.join("") });
export const packed = (answer) => ({
  ...answer,
  headers: { ...answer.headers, "content-encoding": "gzip" },
  body: gzipSync(answer.body),
});

/** A server that does what is asked, but for the methods that a scenario answers itself. */
export function usual(own = {}) {
  return (asked, state, tell) => {
    const { method, message } = asked;
    if (method !== "POST") return own[method]?.(asked, state, tell) ?? text(405);
    const answer = own[message?.method]?.(message, state, asked, tell);
    if (answer) return answer;
    if (!message || message.id === undefined) return text(202);
    if (message.method === "initialize") return json(said(message.id, WELCOME));
    if (message.method === "tools/list") return json(said(message.id, { tools: [TOOL] }));
    if (message.method === undefined) return text(202);
    return json(failed(message.id, -32601, "Method not found"));
  };
}

const UNSAID = new Set([
  "connection",
  "host",
  "content-length",
  "accept-language",
  "accept-encoding",
  "sec-fetch-mode",
]);

/** Listens, over TLS with a certificate. `handle` answers what was asked, and gets a way to write
 * to the open answer. */
export async function listen(handle, host, certificate) {
  const serve = async (request, response) => {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    const body = Buffer.concat(chunks).toString();
    let message;
    try {
      message = JSON.parse(body);
    } catch {}
    const { method, url, headers } = request;
    const told = Object.entries(headers).filter(([name]) => !UNSAID.has(name));
    const asked = { method, url, headers, body, message };
    asked.record = { method, headers: Object.fromEntries(told.sort()), body: message ?? body };
    const answer = await handle(asked, response);
    if (!answer) return request.socket.destroy();
    if (answer === "open") return;
    response.writeHead(answer.status, answer.headers);
    if (answer.pieces) {
      for (const piece of answer.pieces) {
        response.write(piece);
        await new Promise(setImmediate);
      }
      return response.end();
    }
    if (answer.cut) {
      response.write(answer.body);
      setTimeout(() => request.socket.destroy(), 20);
    } else if (answer.open) response.write(answer.body);
    else response.end(answer.body);
  };
  const server = certificate ? createSecureServer(certificate, serve) : createServer(serve);
  server.keepAliveTimeout = 60_000;
  await new Promise((resolve) => server.listen(0, host, resolve));
  return { port: server.address().port, close: () => server.closeAllConnections(), server };
}

/** Starts the servers. `asked` lists what each side was asked in each scenario. */
export async function start(scenarios, host, certificate) {
  const states = new Map();
  const asked = new Map();
  const handle = async ({ url, record, method, message, headers, body }, response) => {
    const [, side, name, ...rest] = url.split(/[/?]/);
    const key = `${side}/${name}`;
    const path = url.slice(key.length + 1);
    const list = asked.get(key) ?? [];
    asked.set(key, list);
    list.push({ ...record, path });
    const state = states.get(key) ?? { base: `/${key}`, count: {}, streams: [] };
    states.set(key, state);
    const at = { method, path, rest, message, headers, body };
    const answer = await scenarios[name].serve(at, state, (more) => response.write(more));
    if (answer?.open) state.streams.push(response);
    return answer;
  };
  return { ...(await listen(handle, host, certificate)), asked };
}
