// Runs the TypeScript and the Rust updater against the same stand-ins for `git` and `docker` and
// prints every difference in what callers get, what is run, the `.env` and the log.
//
//   cargo build -p rakazo-updater --bins --examples
//   node updater/parity/compare.mjs target/debug [scenario name pattern]
//
// Needs 8 GiB free on /, which both updaters ask for before they pull.
import { spawn } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { scenarios, TOKEN } from "./scenarios.mjs";

const [built, pattern = ""] = process.argv.slice(2);
if (!built) throw new Error("usage: compare.mjs <cargo's target folder> [scenario name pattern]");
const REPO = resolve(import.meta.dirname, "../../..");
const FOLDER = `${REPO}/infra/updater`;
const AT_ONCE = 8;
const data = realpathSync(mkdtempSync(join(tmpdir(), "updater-parity-")));
const children = new Set();
process.on("exit", () => {
  for (const child of children) child.kill("SIGKILL");
  rmSync(data, { recursive: true, force: true });
});
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

const bin = `${data}/bin`;
mkdirSync(bin);
for (const program of ["git", "docker"])
  copyFileSync(`${built}/examples/fake`, `${bin}/${program}`);

// Starting the TypeScript from one file takes a fraction of the time.
const resolver = createRequire(createRequire(`${REPO}/package.json`).resolve("tsx"));
for (const [name, entry] of [
  ["index", `${FOLDER}/src/index.ts`],
  ["scheduled", resolve(import.meta.dirname, "scheduled.mts")],
])
  resolver("esbuild").buildSync({
    entryPoints: [entry],
    outfile: `${data}/${name}.mjs`,
    bundle: true,
    alias: { updater: `${FOLDER}/src` },
    platform: "node",
    format: "esm",
    external: ["@axiomhq/*", "@sentry/*"],
    logLevel: "error",
    banner: { js: 'import{createRequire}from"node:module";const require=createRequire("/");' },
  });

const TIME = /\d{4}-\d\d-\d\dT[\d:.]+Z/g;
/** The folder differs, and so do times and made-up passwords. */
function masked(text, home) {
  return text
    .replaceAll(home, "HOME")
    .replace(TIME, "TIME")
    .replace(/(POSTGRES_APP_PASSWORD=)[0-9a-f]{32}\b/g, "$1MADE");
}

function start(kind, scenario, home, port) {
  const [ts, rs] = scenario.scheduled
    ? ["scheduled", "examples/scheduled"]
    : ["index", "rakazo-updater"];
  const [command, args] =
    kind === "ts" ? [process.execPath, [`${data}/${ts}.mjs`]] : [resolve(built, rs), []];
  // A bundle that is started itself starts the server too.
  if (kind === "ts" && scenario.scheduled) args.splice(0, 1, "-e", `import("${data}/${ts}.mjs")`);
  const child = spawn(command, args, {
    cwd: FOLDER,
    env: {
      PATH: `${bin}:${process.env.PATH}`,
      HOME: "/root",
      DOCKER_HOST: "unix:///nowhere.sock",
      LOG_FORMAT: "json",
      NODE_ENV: "production",
      RAKAZO_DEPLOY_DIR: `${home}/deploy`,
      RAKAZO_UPDATER_PORT: String(port),
      RAKAZO_UPDATER_TOKEN: TOKEN,
      ...scenario.settings,
    },
  });
  children.add(child);
  const run = { child, out: "", err: "" };
  run.ended = new Promise((done) => {
    const late = setTimeout(() => child.kill("SIGKILL"), 25_000);
    child.on("close", (code) => {
      clearTimeout(late);
      children.delete(child);
      done(code);
    });
  });
  child.stdout.on("data", (chunk) => {
    run.out += chunk;
  });
  child.stderr.on("data", (chunk) => {
    run.err += chunk;
  });
  return run;
}

function ask(port, { method = "GET", path, body, token = TOKEN, leave }) {
  return new Promise((done) => {
    const headers = token === null ? {} : { authorization: `Bearer ${token}` };
    const request = http.request(
      { host: "127.0.0.1", port, method, path, headers, agent: false },
      (response) => {
        let text = "";
        response.setEncoding("utf8");
        response.on("data", (chunk) => {
          text += chunk;
        });
        response.on("end", () =>
          done({ status: response.statusCode, type: response.headers["content-type"], text }),
        );
      },
    );
    request.on("error", (error) => done({ status: leave ? "left" : error.code }));
    if (leave) setTimeout(() => request.destroy(), leave);
    if (body !== undefined) request.write(typeof body === "string" ? body : JSON.stringify(body));
    request.end();
  });
}

/** What was run. The questions about the checkout are asked together, in no order. */
function calls(home) {
  const lines = existsSync(`${home}/calls`) ? readFileSync(`${home}/calls`, "utf8") : "";
  const together = /"line":"git (rev-parse|remote get-url|--no-optional-locks)/;
  const sorted = [];
  let group = [];
  for (const line of lines.split("\n")) {
    if (together.test(line)) {
      group.push(line);
      continue;
    }
    sorted.push(...group.sort(), line);
    group = [];
  }
  return masked([...sorted, ...group.sort()].join("\n"), home)
    .split("\n")
    .filter(Boolean);
}

/** The fields of a log line that both must write alike. */
function logLine(text) {
  const line = JSON.parse(text);
  const error = line.error?.message ?? line.error;
  const fields = ["level", "message", "http.route", "http.status", "error.report"];
  const own = ["updater.from_tag", "updater.deploy_dir"];
  const values = [...fields, ...own].map((name) => line[name]);
  // Each language words a parser's error its own way.
  const said = error?.replace(/^.* not valid JSON$|^expected .* at line .*$/, "not JSON");
  return [...values, said].map((value) => value ?? "-").join(" ");
}

async function isUp(port, child) {
  for (let i = 0; i < 400 && child.exitCode === null; i++) {
    if ((await ask(port, { path: "/health", token: null })).status === 200) return true;
    await sleep(25);
  }
  return false;
}

async function play(kind, index, scenario) {
  const home = `${data}/${index}-${kind}`;
  const folder = `${home}/deploy`;
  mkdirSync(folder, { recursive: true });
  if (scenario.git) mkdirSync(`${folder}/.git`);
  const env = scenario.env === undefined ? "RAKAZO_IMAGE_TAG=v1.0.0\n" : scenario.env;
  const file = scenario.link ? `${home}/linked` : `${folder}/.env`;
  if (env !== null) writeFileSync(file, env);
  if (scenario.link) symlinkSync(file, `${folder}/.env`);
  writeFileSync(`${home}/world.json`, JSON.stringify({ rules: scenario.rules ?? [] }));
  const port = 26_000 + index * 2 + (kind === "ts" ? 0 : 1);
  const run = start(kind, scenario, home, port);
  const seen = [];
  const logs = () => {
    const lines = run.out
      .split("\n")
      .concat(run.err.split("\n"))
      .filter((line) => line[0] === "{");
    return lines.map((line) => masked(logLine(line), home));
  };
  if (scenario.noStart) {
    const code = await run.ended;
    const said = /(?:Error|failed): ([^\n]+)/.exec(run.err)?.[1];
    return [`exit ${code}`, said];
  }
  if (scenario.scheduled) {
    const code = await run.ended;
    const told = run.out.split("\n").filter((line) => line.startsWith('{"error"'));
    seen.push(`exit ${code}`, ...told.map((line) => masked(line, home)));
  } else {
    if (!(await isUp(port, run.child))) return ["did not start", run.err.slice(-600)];
    const steps = scenario.steps.map((step) => async () => {
      if (step.after) await sleep(step.after);
      if (step.stop) {
        run.child.kill("SIGTERM");
        seen.push(`exit ${await run.ended}`);
        return;
      }
      const answer = await ask(port, step);
      const name = `${step.method ?? "GET"} ${step.path} ${JSON.stringify(step.body) ?? ""}`;
      seen.push(masked(`${name} -> ${answer.status} ${answer.type} ${answer.text}`, home));
    });
    if (scenario.together) await Promise.all(steps.map((step) => step()));
    else for (const step of steps) await step();
    run.child.kill("SIGTERM");
    seen.push(`exit ${await run.ended}`);
    seen.push(...logs());
  }
  seen.push(...calls(home));
  if (existsSync(`${folder}/.env`)) {
    const mode = (statSync(`${folder}/.env`).mode & 0o777).toString(8);
    seen.push(
      masked(`.env ${mode} ${JSON.stringify(readFileSync(`${folder}/.env`, "utf8"))}`, home),
    );
  }
  seen.push(`files ${readdirSync(folder)}`);
  return seen;
}

let [compared, differing] = [0, 0];
const chosen = scenarios.map((scenario, index) => ({ scenario, index }));
const waiting = chosen.filter(({ scenario }) => new RegExp(pattern).test(scenario.name));
const total = waiting.length;
await Promise.all(
  Array.from({ length: AT_ONCE }, async () => {
    for (let next = waiting.shift(); next; next = waiting.shift()) {
      const { scenario, index } = next;
      const [ts, rs] = await Promise.all(["ts", "rs"].map((kind) => play(kind, index, scenario)));
      let same = true;
      for (let at = 0; at < Math.max(ts.length, rs.length); at++) {
        compared++;
        if (ts[at] === rs[at]) continue;
        if (same) console.log(`\n${scenario.name}`);
        same = false;
        console.log(`  ts ${ts[at]?.slice(0, 1500)}\n  rs ${rs[at]?.slice(0, 1500)}`);
      }
      if (!same) differing++;
    }
  }),
);
console.log(`\n${total} scenarios, ${compared} lines compared, ${differing} scenarios differ`);
process.exit(differing ? 1 : 0);
