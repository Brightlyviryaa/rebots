// Stands in for Slack, which trades the code that a workspace's owner comes back with, and for
// Telegram, which says what a bot is called. What each does is the last word of the code or token.
const LARK = ["open.feishu.cn", "open.larksuite.com"];
export const NAMES = ["slack.com", "api.telegram.org", ...LARK];
export const isChatApp = (host) => NAMES.includes(host);

const asked = [];
/** What one world asked for, in no order. */
export const askedOf = (world) =>
  [...new Set(asked.filter((line) => line.includes(world.tag)))].sort();

const LARGE = "x".repeat(70_000);
/** What any service may do. */
const ACTS = {
  moved: () => [302, "", { location: "https://slack.com/elsewhere" }],
  html: () => [200, "<html>"],
  blank: () => [200, ""],
  gone: () => [0],
  huge: () => [200, { ok: true, rest: LARGE, result: { username: "large_bot" } }],
  cut: () => [200, "{", { "content-length": "4000" }],
  list: () => [200, []],
  null: () => [200, null],
  text: () => [200, '"ok"'],
  down: () => [500, { ok: true, result: { username: "down_bot" } }],
  created: () => [201, { ok: true, result: { username: "created_bot" } }],
  marked: () => [200, '\ufeff{"ok":true,"result":{"username":"marked_bot"}}'],
};

/** What Slack says of a workspace, which is the first word of the code. */
const allowed = (workspace, more = {}) => ({
  ...{ ok: true, access_token: "xoxb-token", token_type: "bot", scope: "chat:write" },
  ...{ team: { id: workspace, name: "Our \u202eworkspace" }, authed_user: { id: "U1" } },
  ...more,
});
const SLACK = {
  allows: (id) => [200, allowed(id)],
  renames: (id) => [200, allowed(id, { team: { id, name: "Renamed" }, access_token: "xoxb-new" })],
  nameless: (id) => [200, allowed(id, { team: { id } })],
  blankly: (id) => [200, allowed(id, { team: { id, name: "" } })],
  numbered: (id) => [200, allowed(id, { team: { id, name: 5 } })],
  ownerless: (id) => [200, allowed(id, { authed_user: undefined })],
  owned: (id) => [200, allowed(id, { authed_user: { id: "" } })],
  odd: (id) => [200, allowed(id, { authed_user: "U1" })],
  over: () => [200, { ok: false, error: "invalid_code" }],
  used: () => [200, { ok: false, error: "code_already_used" }],
  overly: () => [200, { ok: 0, error: "invalid_code" }],
  unsaid: () => [200, { error: "invalid_code" }],
  refused: () => [200, { ok: false, error: "bad_client_secret" }],
  overdown: () => [400, { ok: false, error: "invalid_code" }],
  enterprise: (id) => [200, allowed(id, { is_enterprise_install: true })],
  rarely: (id) => [200, allowed(id, { is_enterprise_install: "yes", refresh_token: "x" })],
  smaller: (id) => [200, allowed(id, { is_enterprise_install: false, enterprise: { id: "E" } })],
  renewing: (id) => [200, allowed(id, { refresh_token: "xoxe" })],
  lasting: (id) => [200, allowed(id, { refresh_token: "" })],
  teamless: () => [200, allowed("", { team: null })],
  unnamed: () => [200, allowed("")],
  tokenless: (id) => [200, allowed(id, { access_token: "" })],
  tokens: (id) => [200, allowed(id, { access_token: { a: 1 } })],
  yes: (id) => [200, allowed(id, { ok: "yes" })],
};

const named = (username) => [200, { ok: true, result: { id: 1, is_bot: true, username } }];
const TELEGRAM = {
  named: () => named("our_bot"),
  other: () => named("@other_bot"),
  spaced: () => named("  spaced_bot \n"),
  short: () => named("bot"),
  long: () => named("b".repeat(33)),
  longest: () => named("b".repeat(32)),
  digit: () => named("1robot"),
  accent: () => named("röbot"),
  empty: () => named(""),
  spaces: () => named("  "),
  numbered: () => named(12_345),
  nameless: () => [200, { ok: true, result: {} }],
  nobody: () => [200, { ok: true, result: null }],
  resultless: () => [200, { ok: true }],
  worded: () => [200, { ok: "yes", result: { username: "worded_bot" } }],
  refused: () => [401, { ok: false, error_code: 401, description: "Unauthorized" }],
  quiet: () => [200, { ok: false }],
  late: () => [200, { ok: true, result: { username: "late_bot" } }, { wait: "9000" }],
};

export function answer({ method, host, path, headers, body }) {
  // Only the TypeScript API asks for more, to be ready for what people write.
  if (LARK.includes(host))
    return [200, { code: 0, tenant_access_token: "t", expire: 7200, bot: { open_id: "ou" } }];
  if (/^\/bot.*(?<!\/getMe)$/.test(path)) return [200, { ok: true, result: {} }];
  const { "content-type": type, authorization } = headers;
  asked.push(JSON.stringify([method, host, path, type, authorization, body]));
  if (path === "/elsewhere") return [404, ""];
  if (host === "slack.com") {
    const [, workspace, word] =
      new URLSearchParams(body).get("code")?.match(/^(.*)-([^-]*)$/) ?? [];
    return (SLACK[word] ?? ACTS[word] ?? SLACK.over)(workspace);
  }
  const word = path.match(/^\/bot(.*)\/getMe$/)?.[1].match(/[^-]*$/)[0];
  return (TELEGRAM[word] ?? ACTS[word] ?? TELEGRAM.refused)();
}
