// What people and callers can tell of a failure, in the same words for both clients.

/** A message without what only Node says: the parts of a wrong answer, where JSON goes wrong,
 * the unused end of a connection, and how to make Node trust more. */
function plainly(name, message) {
  if (name.endsWith("ZodError")) return "wrong";
  if (name === "SyntaxError" && !/^Unexpected (?:token|end)|^"[^"]*" is/.test(message))
    return "wrong";
  // Rust does not repeat the password.
  if (message.startsWith("Request cannot be constructed from a URL that includes credentials"))
    return "MCP URL must not contain credentials or a fragment";
  return message.replace(/ - Local \(.*\)$|; if the root CA is installed locally.*$/, "");
}

/** What people and callers can tell of a failure. */
export function toldByNode(error) {
  const code = error.code === undefined ? null : String(error.code);
  const isStatus = ["StreamableHTTPError", "SseError"].includes(error.constructor.name);
  const { name } = error.constructor;
  const known = {
    Error: error.name,
    $ZodError: "ZodError",
    UrlElicitationRequiredError: "McpError",
    ...(/that includes credentials/.test(error.message) && { TypeError: "Error" }),
  };
  return {
    name: known[name] ?? name,
    message: plainly(error.name, error.message),
    // A refusal's name tells what callers get.
    code: isStatus || name.startsWith("McpOAuth") ? null : code,
    status: isStatus && Number(code) > 0 ? Number(code) : null,
  };
}
export function toldByRust({ name, message, code, status }) {
  const isRefused = name === "EgressRefused";
  return {
    name: isRefused ? "ConnectionSetupError" : name,
    message: plainly(name, message),
    code: isRefused ? null : code,
    status,
  };
}
