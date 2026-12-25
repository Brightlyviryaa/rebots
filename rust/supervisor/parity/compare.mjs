// Runs the TypeScript and the Rust supervisor against the same scripted Docker daemon and prints
// every difference in what callers, Docker and the computers receive, and in the log.
//
//   node supervisor/parity/compare.mjs <rakazo-supervisor> [scenario name pattern]
//
// Needs root, because the homes belong to the computers' user, and port 6080 and 7070 on 127.0.0.2.
import { spawn } from "node:child_process";
import { chownSync, mkdirSync, rmSync } from "node:fs";
import http from "node:http";
import { resolve } from "node:path";
import { fakeDocker } from "./fake-docker.mjs";
import { data } from "./places.mjs";
import { scenarios } from "./scenarios.mjs";

const [binary, pattern = ""] = process.argv.slice(2);
if (!binary) throw new Error("usage: compare.mjs <rakazo-supervisor> [scenario name pattern]");
const REPO = resolve(import.meta.dirname, "../../..");
const FOLDER = `${REPO}/infra/sandboxes/supervisor`;
const TOKEN = "fixture-token-fixture-token-fixture-1";
const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}/g;
const AT_ONCE = 4;
/** Docker sends these ports of a computer to the host. */
const PUBLISHED = { "6080/tcp": "16080", "7070/tcp": "17070" };

const children = new Set();
process.on("exit", () => {
  for (const child of children) child.kill("SIGKILL");
  rmSync(data, { recursive: true, force: true });
});

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const masked = (text) => text?.replace(UUID, "UUID");

for (const bot of ["bot-1", "bot-2", "bot-3", "bot-bad"]) {
  mkdirSync(`${data}/homes/${bot}`, { recursive: true });
  chownSync(`${data}/homes/${bot}`, 1000, 1000);
}
mkdirSync(`${data}/homes/bot-bad/root-owned`);

/** What a computer's control service was asked, and how it answers. */
const control = { mode: "ok", log: [] };

function screenPage(request, response) {
  response.writeHead(request.url === "/embed.html" ? 200 : 404);
  response.end("x");
}

function controlService(request, response) {
  let body = "";
  request.on("data", (chunk) => {
    body += chunk;
  });
  request.on("end", () => {
    control.log.push(masked(`${request.headers.authorization?.slice(0, 7)} ${body}`));
    if (control.mode === "drop") return request.socket.destroy();
    const { steps, observe } = JSON.parse(body);
    const seen = observe ? { observation: { image: "aGk=", width: 1, height: 1.5 } } : {};
    const answers = {
      ok: [200, { completed: steps.length, ...seen }],
      error: [500, { error: "boom" }],
      none: [200, {}],
    };
    const [status, answer] = answers[control.mode];
    response.writeHead(status, { "content-type": "application/json" });
    response.end(JSON.stringify(answer));
  });
}

function listen(handler, port, host) {
  return new Promise((done) => http.createServer(handler).listen(port, host, done));
}

function start(kind, port, socket, env) {
  const [command, args] =
    kind === "ts" ? ["node", ["--import", "tsx", "src/index.ts"]] : [resolve(binary), [REPO]];
  const child = spawn(command, args, {
    cwd: FOLDER,
    env: {
      PATH: process.env.PATH,
      HOME: "/root",
      LOG_FORMAT: "json",
      RAKAZO_ENV_FILE: "none",
      NODE_ENV: "production",
      DOCKER_SOCKET: socket,
      SUPERVISOR_PORT: String(port),
      SANDBOX_SUPERVISOR_TOKEN: TOKEN,
      DATA_DIR: data,
      RAKAZO_COMPUTER_IMAGE: "rakazo/computer:local",
      ...env,
    },
  });
  children.add(child);
  child.on("exit", () => children.delete(child));
  const run = { child, said: "" };
  for (const stream of [child.stdout, child.stderr])
    stream.on("data", (chunk) => {
      run.said += chunk;
    });
  return run;
}

function ask(port, method, path, headers, body, { leave } = {}) {
  return new Promise((done) => {
    const options = { host: "127.0.0.1", port, method, path, headers, agent: false };
    const request = http.request(options, (response) => {
      let text = "";
      response.setEncoding("utf8");
      response.on("data", (chunk) => {
        text += chunk;
      });
      response.on("error", () => done({ status: "cut" }));
      response.on("end", () => {
        const { "content-type": type, location } = response.headers;
        done({ status: response.statusCode, type, location: masked(location), body: text });
      });
    });
    request.on("error", (error) => done({ status: error.code }));
    if (leave)
      setTimeout(() => {
        request.destroy();
        done({ status: "left" });
      }, leave);
    if (body !== undefined) request.write(body);
    request.end();
  });
}

/** JSON written alike, however a language prints its numbers. */
function sameJson(text) {
  try {
    return JSON.stringify(JSON.parse(text));
  } catch {
    return text;
  }
}

/** dockerode repeats a creation's options in the query, where Docker reads only `name`. */
function dockerLine([method, path = "", body]) {
  if (path.startsWith("/images/create")) return `${method} ${path}`;
  let line = `${method} ${path}`;
  let options = body;
  if (/^\/(containers|networks)\/create/.test(path)) {
    const { pathname, searchParams } = new URL(path, "http://docker");
    const name = pathname.startsWith("/containers") && searchParams.get("name");
    line = `${method} ${pathname}${name ? `?name=${name}` : ""}`;
    options = { ...body, name: undefined };
  }
  return masked(`${line} ${JSON.stringify(options) ?? ""}`).replace(/\w{4}e{60}/g, "EXEC");
}

/** A log line's fields that both must write alike. The wording of a parser's error may differ. */
function logLine(text) {
  const line = JSON.parse(text);
  let error = line.error?.message ?? line.error;
  if (line.message === "http.request.failed") error = "thrown";
  else if (/prematurely|was aborted/.test(error)) error = "the client left";
  else if (/near_limit/.test(line.message)) error = undefined;
  const fields = ["level", "message", "http.route", "http.status", "error.report"];
  const read = ["pids.current", "memory.current"];
  const values = [...fields, ...read].map((key) => line[key]);
  return masked([...values, error?.replace(/^Error: /, "")].map((value) => value ?? "-").join(" "));
}

async function isUp(port, child) {
  for (let i = 0; i < 400 && child.exitCode === null; i++) {
    if ((await ask(port, "GET", "/health", {})).status === 200) return true;
    await sleep(25);
  }
  return false;
}

async function play(kind, port, scenario) {
  const socket = `${data}/${kind}-${port}.sock`;
  const docker = fakeDocker(socket, { hostPorts: PUBLISHED, ...scenario.docker });
  scenario.setup?.(docker);
  const run = start(kind, port, socket, scenario.env);
  const up = await isUp(port, run.child);
  if (scenario.noStart || !up) {
    run.child.kill();
    docker.close();
    const said = scenario.noStart ? run.said.match(scenario.noStart)?.[0] : run.said.slice(-500);
    return { steps: [{ step: "start", up, said }], logs: [] };
  }
  const steps = [];
  const context = { d: docker, ids: [], control };
  const keep = (step, answer) => {
    const asked = docker.s.log.splice(0).map(dockerLine);
    steps.push({
      step,
      answer: answer && { ...answer, body: masked(sameJson(answer.body)) },
      docker: scenario.unordered ? asked.sort() : asked,
      // Scenarios that run at once share the service.
      control: scenario.control ? control.log.splice(0) : undefined,
    });
  };
  await sleep(scenario.settle ?? 300);
  control.log.length = 0;
  keep("boot");
  for (const step of scenario.steps) {
    if (typeof step === "function") {
      await step(context);
      continue;
    }
    const [method, target, content, extra, options] = step;
    const path = typeof target === "function" ? target(context) : target;
    const all = {
      authorization: `Bearer ${TOKEN}`,
      "x-rakazo-bot-id": "bot-1",
      "x-rakazo-space-id": "space-1",
      ...(content !== undefined && { "content-type": "application/json" }),
      ...extra,
    };
    const headers = Object.fromEntries(Object.entries(all).filter(([, value]) => value !== null));
    const body = typeof content === "object" ? JSON.stringify(content) : content;
    const answer = await ask(port, method, path, headers, body, options);
    await sleep(options?.wait ?? 15);
    const made = answer.body?.match(/^\{"id":"([^"]+)"/)?.[1];
    if (made && !context.ids.includes(made)) context.ids.push(made);
    keep(`${method} ${path} ${(body ?? "").slice(0, 80)}`, answer);
  }
  const ended = new Promise((done) => run.child.on("exit", done));
  run.child.kill("SIGTERM");
  steps.push({ step: "stop", code: await Promise.race([ended, sleep(4_000).then(() => "stuck")]) });
  run.child.kill("SIGKILL");
  docker.close();
  const lines = run.said.split("\n").filter((line) => line.startsWith("{") && line.endsWith("}"));
  // How often the wait for the start asked differs.
  const logs = lines.map(logLine).filter((line) => !/completed \/health 200/.test(line));
  return { steps, logs: logs.sort() };
}

let ports = 21_000;
let compared = 0;
let differences = 0;

async function compare(name) {
  ports += 2;
  const [port, scenario] = [ports, scenarios[name]];
  const ts = await play("ts", port, scenario);
  const rust = await play("rust", port + 1, scenario);
  const report = [];
  const check = (what, left, right) => {
    const [a, b] = [left, right].map((value) => JSON.stringify(value, null, 1));
    if (a !== b) report.push(`  ${what}\n   ts   ${a}\n   rust ${b}`);
  };
  for (let i = 0; i < Math.max(ts.steps.length, rust.steps.length); i++) {
    compared++;
    for (const key of ["answer", "docker", "control", "up", "said", "code"])
      check(`${ts.steps[i]?.step} [${key}]`, ts.steps[i]?.[key], rust.steps[i]?.[key]);
  }
  check("log", ts.logs, rust.logs);
  differences += report.length;
  console.log(report.length ? `DIFF ${name}\n${report.join("\n")}` : `same ${name}`);
}

await Promise.all([
  listen(screenPage, 6080, "127.0.0.2"),
  listen(controlService, 7070, "127.0.0.2"),
  listen(screenPage, 16080, "127.0.0.1"),
  listen(controlService, 17070, "127.0.0.1"),
]);
const names = Object.keys(scenarios).filter((name) => name.match(pattern));
const queue = names.filter((name) => !scenarios[name].control);
const worker = async () => {
  while (queue.length) await compare(queue.shift());
};
await Promise.all(Array.from({ length: AT_ONCE }, worker));
for (const name of names.filter((name) => scenarios[name].control)) await compare(name);
console.log(`${compared} steps compared, ${differences} differences`);
process.exit(differences ? 1 : 0);
