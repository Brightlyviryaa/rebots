// What a tool server was asked, without what the two official libraries do differently and no
// server minds.

/** A message without how to report progress, which only the Rust library says, and with its
 * fields in one order. */
function plainly(value, name) {
  if (!value || typeof value !== "object") return value;
  if (Array.isArray(value)) return value.map((one) => plainly(one));
  const fields = Object.entries(value).filter(([key]) => key !== "progressToken");
  if (fields.length === 0 && name === "_meta") return undefined;
  const plain = fields.sort().map(([key, field]) => [key, plainly(field, key)]);
  const said = plain.filter(([, field]) => field !== undefined);
  return name === "params" && said.length === 0 ? undefined : Object.fromEntries(said);
}

/** Whether both libraries say this at all times. What is said as a connection closes may or may
 * not arrive, and only Rust tells a server that the session begins before it looks at which
 * version that speaks. */
const isTold = ({ body, headers }) =>
  body?.method !== "notifications/cancelled" &&
  (body?.method !== "notifications/initialized" ||
    /^202[4-6]-/.test(headers["mcp-protocol-version"]));

/** What a server was asked. */
export const plainlyAsked = (list) => (list ?? []).filter(isTold).map((one) => plainly(one));

/** The same without the stream for what a server says of its own accord. Only TypeScript asks for
 * one where the server began no session. `given` are the headers of the person. */
export const withoutStream = (list, given = []) => {
  const own = Object.fromEntries(given.map(([name, value]) => [name.toLowerCase(), value]));
  const accepts = ["text/event-stream", own.accept];
  return list.filter(
    ({ method, headers }) =>
      method !== "GET" ||
      !accepts.includes(headers.accept) ||
      !headers["mcp-protocol-version"] ||
      headers["last-event-id"] ||
      headers["mcp-session-id"] !== own["mcp-session-id"],
  );
};
