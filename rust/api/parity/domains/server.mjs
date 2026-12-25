import http from "node:http";
import { UPDATER } from "../world.mjs";

const official = {
  repoUrl: "https://github.com/elie222/rakazo",
  branch: "main",
  channel: "main",
};
const lastRun = {
  startedAt: "2026-01-01T00:00:00.000Z",
  finishedAt: null,
  ok: true,
  fromCommit: null,
  toCommit: "c",
  fromTag: null,
  toTag: "t",
  strategy: "pull",
  repoUrl: "r",
  branch: "main",
  restart: "manual",
  restartAdvice: "",
  error: null,
  steps: [{ name: "pull", ok: true, detail: "d", more: 1 }],
  more: 1,
};
const capabilities = { mainChannel: true, asyncApply: true };
const state = { running: true, currentTag: "a", previousTag: 4, lastRun, capabilities };

/** What stands in for the updater answers: a status and a body for each path. */
let answers = {};
let isListening = false;
const updated = (next) => async () => {
  answers = next;
};

export async function seed(world) {
  await world.person("chief");
  await world.session("chief", "chief", "org");
  await world.insert("member", {
    id: world.id("org-chief"),
    organizationId: world.id("org"),
    userId: world.id("chief"),
    role: "member",
    createdAt: new Date(),
  });
  await world.owner.query(`UPDATE "user" SET "serverAdmin" = true WHERE "id" = $1`, [
    world.id("bob"),
  ]);
  if (isListening) return;
  isListening = true;
  await new Promise((resolve) => {
    const server = http.createServer(async (request, response) => {
      let body = "";
      for await (const chunk of request) body += chunk;
      const [status, answer] = answers[request.url] ?? [404, "{}"];
      if (status === "gone") return request.socket.destroy();
      const posts = request.url !== "/state";
      const asked =
        request.headers.authorization === `Bearer ${UPDATER.token}` &&
        request.method === (posts ? "POST" : "GET") &&
        body === (posts ? JSON.stringify(official) : "");
      response.writeHead(asked ? status : 500, { "content-type": "application/json" });
      response.end(typeof answer === "string" ? answer : JSON.stringify(answer));
    });
    server.listen(UPDATER.port, "127.0.0.1", resolve);
  });
}

const call = (path, as, input = {}, extra = {}) => ({
  call: path,
  as,
  name: `${path} ${as} ${JSON.stringify(input)}`,
  input,
  ...extra,
});
const update = (path, name, next) => ({
  call: `updater/${path}`,
  as: "bob",
  name: `updater/${path} ${name}`,
  before: updated(next),
});
const plan = {
  upToDate: 1,
  currentTag: "a",
  targetTag: "b",
  targetCommit: null,
  reason: "because",
};
const ready = { "/state": [200, state] };

export const steps = [
  ...["ann", "bob", "chief"].flatMap((as) => [
    call("releaseFreshness", as),
    call("updater/status", as, undefined, { before: updated(ready) }),
    call("accessGrants/list", as, undefined),
  ]),
  call("accessGrants/codes", "bob", undefined),
  call("accessGrants/create", "bob", { email: "a@example.com", creditCents: 100, freeMonths: 0 }),
  call("accessGrants/revoke", "bob", { id: "x" }),
  update("status", "older than the app", { "/state": [200, { ...state, capabilities: {} }] }),
  update("status", "that says nothing", { "/state": [200, "null"] }),
  update("status", "with an odd last run", {
    "/state": [200, { ...state, running: "yes", lastRun: { ok: true } }],
  }),
  update("status", "that fails", { "/state": [500, { error: "  broken  " }] }),
  update("status", "that is gone", { "/state": ["gone"] }),
  update("status", "that babbles", { "/state": [200, "{"] }),
  update("status", "that refuses", { "/state": [403, { error: " no " }] }),
  update("status", "that refuses in silence", { "/state": [403, "nope"] }),
  update("check", "of an older updater", { "/state": [200, { ...state, capabilities: {} }] }),
  update("check", "that works", { ...ready, "/plan": [200, plan] }),
  update("check", "with odd fields", { ...ready, "/plan": [200, { upToDate: true, reason: 5 }] }),
  update("check", "that fails", { ...ready, "/plan": [502, "x"] }),
  update("check", "over the limit", { ...ready, "/plan": [200, " ".repeat(600_000)] }),
  update("apply", "that starts", { ...ready, "/apply?async=1": [202, { started: true }] }),
  update("apply", "that is refused", { ...ready, "/apply?async=1": [409, { error: "Busy" }] }),
  call("updater/apply", "ann", undefined),

  ...["deployment/get", "security/events"].map((path) => call(path, "bob", undefined)),
  call("deployment/update", "bob", {}),
  call("cloudComputers/size/get", "ann", { scope: "account" }),
  call("cloudComputers/size/set", "ann", { scope: "account", size: "standard" }),
  call("feedback/submit", "ann", { kind: "bug", description: "It broke" }),
  ...["accountDeletion", "computerUsage", "endTrial", "refresh", "status", "portal"].map((path) =>
    call(`billing/${path}`, "ann", undefined),
  ),
  ...["checkout", "switchToYearly", "startStorePurchase", "abandonStorePurchase"].map((path) =>
    call(`billing/${path}`, "ann", undefined),
  ),
  call("billing/claimReferral", "ann", { code: "abcdefgh" }),
  call("billing/redeemCreditCode", "ann", { code: "abcdefgh" }),
  call("billing/selectFunding", "ann", { funding: "credits" }),
  call("analytics/screen", "ann", { screen: "chat", surface: "web" }),
  call("analytics/starterCreditRecovery", "ann", { step: "shown", surface: "web" }),
  call("analytics/desktopCheckout", "ann", { step: "opened" }),
  call("analytics/modelSignInStep", "ann", { loginId: "x", step: "code_copied" }),
];
export const tables = ["audit_events", "security_events"];
