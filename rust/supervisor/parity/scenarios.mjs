// What both supervisors are asked, and what their Docker does meanwhile. A step is a request,
// `[method, path, body, headers, options]`, or a function that changes something in Docker.
import { data } from "./places.mjs";

const home = (b) => `${data}/homes/${b}`;
const make = (b = "bot-1", s = "space-1", x = {}) => ({
  botId: b,
  spaceId: s,
  homePath: home(b),
  ...x,
});
const id =
  (rest = "") =>
  (c) =>
    `/computers/${c.ids.at(-1)}${rest}`;
const PNG = "GEOM 1024 768\nCURSOR X=1 Y=2 SCREEN=0 \nWINDOW 77\nTITLE Some page\nIMAGE aGVsbG8=\n";
const observe = { on: "import -window root", out: [[1, PNG]] };
const lease = (l, s) => ({
  "x-rakazo-screen-lease-id": l,
  ...(s ? { "x-rakazo-screen-id": s } : {}),
});
const other = (b, s = "space-1") => ({ "x-rakazo-bot-id": b, "x-rakazo-space-id": s });
export const scenarios = {
  life: {
    steps: [
      ["GET", "/health", undefined, { authorization: null }],
      ["HEAD", "/health"],
      ["GET", "/nothing"],
      ["GET", "/nothing", undefined, { authorization: null }],
      ["GET", "/diagnostics/egress"],
      ["POST", "/computers", make(), { authorization: "bearer wrong" }],
      ["POST", "/computers", make("bot-2")],
      ["POST", "/computers", "{"],
      ["POST", "/computers", { botId: "" }],
      ["POST", "/computers", make("bot-1", "space-1", { timezone: 3 })],
      ["POST", "/computers", make("bot-1", "space-1", { homePath: "/etc" })],
      ["POST", "/computers", make("bot-bad"), other("bot-bad")],
      [
        "POST",
        "/computers",
        make("bot-1", "space-1", { timezone: "asia/tokyo", language: "JA_jp" }),
      ],
      [
        "POST",
        "/computers",
        make("bot-1", "space-1", { timezone: "Asia/Tokyo", language: "ja-JP" }),
      ],
      ["GET", id()],
      ["GET", id(), undefined, other("bot-2")],
      ["GET", id(), undefined, { "x-rakazo-bot-id": null }],
      ["GET", "/computers/nope"],
      ["PUT", id()],
      ["POST", id("/exec/"), {}],
      ["POST", "/computers", make("bot-1", "space-1", { timezone: "Not/AZone" })],
      ["GET", id()],
      ["POST", id("/stop")],
      ["GET", id()],
      ["POST", id("/exec"), { argv: ["true"] }],
      ["POST", "/computers", make()],
      ["POST", id("/stop"), undefined, { "x-rakazo-discard-unsaved": "1" }],
      ["POST", id("/stop"), undefined, other("bot-1", "space-2")],
      ["POST", "/computers/none/stop"],
      ["POST", "/computers", make()],
      ["DELETE", id(), undefined, other("bot-2")],
      ["DELETE", id(), undefined, { "x-rakazo-bot-id": null }],
      ["DELETE", id()],
      ["DELETE", id()],
      ["GET", id()],
      ["POST", "/computers", "x".repeat(1100000)],
      ["POST", "/computers/x/stop", "x".repeat(1100000)],
      ["POST", "/computers/x/other", "x".repeat(1100000)],
      ["POST", "/computers/x/files", "x".repeat(1100000)],
    ],
  },
  exec: {
    env: { SANDBOX_COMMAND_TIMEOUT_MS: "7000" },
    setup: (d) =>
      d.s.rules.push(
        {
          on: "say",
          out: [
            [1, "a\n"],
            [2, "b"],
            [1, "\u00e9\u{1f600}", 30],
          ],
        },
        { on: "fail", out: [[2, "bad"]], code: 3 },
        { on: "late", out: [[2, "x"]], code: 124 },
        {
          on: "own124",
          out: [[1, "x"]],
          code: 124,
        },
        {
          code: 1,
          on: (a) => a[0] === "sh" && /rakazo-command/.test(a[3] ?? ""),
        },
        { on: "raw", raw: true, out: [[1, "plain terminal output"]] },
        {
          on: "split",
          raw: true,
          out: [
            [1, Buffer.from([1, 0, 0, 0, 0, 0, 0, 4, 0xf0])],
            [1, Buffer.from([0x9f, 0x98, 0x80]), 30],
            [1, Buffer.from([1, 0, 0, 0, 0, 0, 0, 1, 65])],
          ],
        },
      ),
    steps: [
      ["POST", "/computers", make()],
      ["POST", id("/exec"), { argv: ["say"] }],
      ["POST", id("/exec"), { argv: [] }],
      [
        "POST",
        id("/exec"),
        { argv: ["fail"], cwd: "/tmp", env: { A: "1", B: "x=y" }, timeoutMs: 1500 },
      ],
      ["POST", id("/exec"), { argv: ["late"], timeoutMs: 99999999 }],
      ["POST", id("/exec"), { argv: ["raw"] }],
      ["POST", id("/exec"), { argv: ["split"] }],
      ["POST", id("/exec"), { argv: "x" }],
      ["POST", id("/exec"), { argv: ["a"], timeoutMs: 1.5 }],
      ["POST", id("/exec"), { argv: ["a"], env: { A: 1 } }],
      ["POST", id("/exec"), { argv: ["a"], cwd: null }],
      ["POST", "/computers/zz/exec", { argv: ["a"] }],
      ["POST", id("/exec"), { argv: ["a"] }, other("bot-9")],
      ({ d }) =>
        d.s.fail.push({
          m: "POST",
          p: /\/exec$/,
          code: 500,
          message: "OCI runtime error",
          times: 1,
        }),
      ["POST", id("/exec"), { argv: ["a"] }],
      ["GET", id("/screen"), undefined, lease("r:1", "s1")],
      ["POST", id("/exec"), { argv: ["a"] }, { "x-rakazo-screen-id": "s1" }],
      ["POST", id("/exec"), { argv: ["a"] }],
    ],
  },
  files: {
    setup: (d) =>
      d.s.rules.push(
        { on: "missing.txt", out: [[2, "No such file"]], code: 1 },
        { on: "big.txt", code: 42 },
        { on: "quiet", code: 1 },
        { on: "b64encode", out: [[1, "aGVsbG8=\n"]] },
        { on: "scandir", out: [[1, '[{"path": "a", "kind": "dir", "size": 1}]\n']] },
        {
          on: (a) => a[2]?.includes("sys.stdin.buffer") && a[3].endsWith("denied"),
          wantStdin: "end",
          out: [[2, "Permission denied"]],
          code: 1,
        },
        { on: "sys.stdin.buffer", wantStdin: "end" },
      ),
    steps: [
      ["POST", "/computers", make()],
      ["GET", id("/files")],
      ["GET", id("/files?path=/a/./b%20c+d")],
      ["GET", id("/files?path=../x")],
      ["GET", id("/files?path=a%5C..%5Cb")],
      ["GET", id("/files?path=a&mode=read")],
      ["GET", id("/files?path=a&mode=read&maxBytes=10")],
      ["GET", id("/files?path=a&mode=read&maxBytes=")],
      ["GET", id("/files?path=a&mode=read&maxBytes=-1")],
      ["GET", id("/files?path=a&mode=read&maxBytes=1.5")],
      ["GET", id("/files?path=big.txt&mode=read&maxBytes=5")],
      ["GET", id("/files?path=missing.txt&mode=read")],
      ["GET", id("/files?path=quiet")],
      ["GET", id("/files?path=quiet&mode=read")],
      ["POST", id("/files"), { path: "x/y.txt", content: "aGVsbG8" }],
      ["POST", id("/files"), { path: "/run.sh", content: "aGVs\nbG8=", executable: true }],
      ["POST", id("/files"), { path: "", content: "" }],
      ["POST", id("/files"), { path: "denied", content: "YQ==" }],
      ["POST", id("/files"), { path: "../x", content: "" }],
      ["POST", id("/files"), { path: "x" }],
      ["POST", id("/files"), { path: "x", content: "", executable: null }],
      ["POST", id("/files"), { path: "large", content: "QUJD".repeat(500000) }],
      ["GET", id("/files"), undefined, other("bot-7")],
    ],
  },
  screens: {
    env: { SANDBOX_TEAM_SCREEN_LIMIT: "2" },
    setup: (d) =>
      d.s.rules.push(
        { on: "CTRL_FAIL", code: 1 },
        {
          on: (a) => a[2]?.includes("RAKAZO_CONTROL_RELEASED"),
          out: [[1, "RAKAZO_CONTROL_RELEASED\n"]],
        },
      ),
    steps: [
      ["POST", "/computers", make()],
      ["GET", id("/screen"), undefined, lease("r:1", "s1")],
      ["GET", id("/screen"), undefined, lease("q:0", "s1")],
      ["GET", id("/screen"), undefined, lease("r:2", "s1")],
      ["GET", id("/screen"), undefined, lease("r:1", "s1")],
      ["GET", id("/screen"), undefined, lease("r:1", "s2")],
      ["GET", id("/screen"), undefined, lease("r:1", "s3")],
      ["DELETE", id("/screen"), undefined, lease("r:1", "s1")],
      [
        "DELETE",
        id("/screen"),
        undefined,
        { ...lease("r:2", "s1"), "x-rakazo-preserve-screen": "1" },
      ],
      ["GET", id("/screen"), undefined, lease("r:1", "s3")],
      ["DELETE", id("/screen"), undefined, lease("r:1", "s3")],
      ["GET", id("/screen"), undefined, lease("r:9", "s3")],
      [
        "DELETE",
        id("/screen"),
        undefined,
        { ...lease("r:9", "s3"), "x-rakazo-cancel-run-work": "1" },
      ],
      ["POST", id("/screen-mode"), { interactive: true }],
      ["POST", id("/screen-mode"), { interactive: true, controlToken: "a b" }],
      ["POST", id("/screen-mode"), { interactive: true, controlToken: "tok-1" }],
      ["POST", id("/observe")],
      ["POST", id("/screen-mode"), { interactive: false, revokeControl: false }],
      ["POST", id("/screen-mode"), { interactive: false, controlToken: "tok-1" }],
      ["POST", id("/screen-mode"), { interactive: false }],
      ["POST", id("/terminal"), { controlToken: "tok-1" }],
      ["POST", id("/terminal"), { controlToken: "tok-1", cwd: "a/it's" }],
      ["POST", id("/terminal"), { controlToken: "tok-1", cwd: ".." }],
      ["POST", id("/terminal"), {}],
      ({ d }) =>
        d.s.rules.unshift({
          on: (a, e) => a[0] === "bash" && e.options.Env.some((x) => x === "PIP_USER=1"),
          code: 75,
          times: 1,
        }),
      ["POST", id("/terminal"), { controlToken: "tok-1" }],
      ({ d, ids }) => {
        const c = d.find(ids[0]);
        d.s.stop(c);
        d.s.start(c);
      },
      ["GET", id("/screen"), undefined, lease("a:1", "s1")],
      ({ d }) =>
        d.s.rules.unshift(
          { on: "view-token", code: 1, out: [[2, "no display\n"]], times: 1 },
          { on: "tail -c 4000", out: [[1, "browser log"]] },
        ),
      ["GET", id("/screen"), undefined, lease("a:1", "s2")],
      ["GET", id("/screen"), undefined, lease("a:1", "s2")],
      ["DELETE", id("/screen"), undefined, other("bot-5")],
      ["DELETE", "/computers/none/screen"],
      ({ d, ids }) => d.s.stop(d.find(ids[0])),
      ["DELETE", id("/screen"), undefined, lease("a:1", "s1")],
      ["GET", id("/screen"), undefined, lease("a:1", "s1")],
    ],
  },
  release: {
    setup: (d) => d.s.rules.push(observe),
    steps: [
      ["POST", "/computers", make()],
      ["DELETE", id("/screen"), undefined, { "x-rakazo-cancel-run-work": "1" }],
      ["DELETE", id("/screen")],
      ["GET", id("/screen")],
      ["DELETE", id("/screen")],
      ({ d }) => d.s.rules.unshift({ on: () => true, code: 1, out: [[2, "stuck"]], times: 1 }),
      ["DELETE", id("/screen"), undefined, { "x-rakazo-cancel-run-work": "1" }],
      ["GET", id("/screen")],
      ["DELETE", id("/screen"), undefined, { "x-rakazo-preserve-screen": "1" }],
      ({ d }) => d.s.rules.unshift({ on: () => true, code: 1, times: 1 }),
      ["POST", id("/stop")],
      ["GET", id()],
      ["POST", "/computers", make()],
      ({ d }) =>
        d.s.fail.push({ m: "POST", p: /\/stop/, code: 500, message: "tried to kill", times: 1 }),
      ["POST", id("/stop"), undefined, { "x-rakazo-discard-unsaved": "1" }],
    ],
  },
  acts: {
    setup: (d) => d.s.rules.push(observe),
    steps: [
      ["POST", "/computers", make()],
      ["POST", id("/observe")],
      [
        "POST",
        id("/actions"),
        {
          actions: [
            { kind: "key", key: "Enter", modifiers: ["ctrl"] },
            { kind: "pointer", x: 1, y: 2.5, type: "click" },
            { kind: "scroll", direction: "left", amount: 2 },
            { kind: "wait", ms: 10 },
            { kind: "open", path: "a b.html" },
            { kind: "open", path: "https://a.example" },
            { kind: "launch", application: "Firefox", uri: "u" },
            { kind: "focus", application: "gimp" },
            { kind: "clipboard", text: "é'\"" },
          ],
          settleMs: 5,
        },
      ],
      ["POST", id("/actions"), { actions: [], observe: false }],
      ["POST", id("/actions"), { actions: [{ kind: "open", path: "../a" }] }],
      ["POST", id("/actions"), { actions: [{ kind: "wait", ms: 1 }], observe: false }],
      ["POST", id("/actions"), { actions: Array(25).fill({ kind: "wait", ms: 1 }) }],
      ["POST", id("/actions"), { actions: [], settleMs: 6000 }],
      ["POST", id("/actions"), {}],
      ["POST", id("/input"), { input: { kind: "key", key: "a" }, leaseId: "l" }],
      ["POST", id("/input"), { input: { kind: "pointer" } }],
      ["POST", id("/input"), { input: { kind: "clipboard", text: "x", type: "move" } }],
      ["POST", id("/input"), { input: { kind: "scroll" } }],
      [
        "POST",
        id("/input"),
        {
          input: { kind: "pointer", type: "move", x: -3, y: 1e21, button: "right" },
          leaseId: null,
        },
      ],
      ({ d }) => d.s.rules.unshift({ on: "xdotool\nkey", code: 1, times: 1 }),
      ["POST", id("/input"), { input: { kind: "key", key: "a" } }],
      ({ d }) =>
        d.s.rules.unshift({ on: "json.loads(sys.argv[1])", code: 1, out: [[2, "nope"]], times: 1 }),
      ["POST", id("/actions"), { actions: [{ kind: "wait", ms: 1 }] }],
      ({ d }) => {
        d.s.rules.length = 0;
      },
      ["POST", id("/observe")],
      ["POST", id("/observe"), undefined, other("b")],
    ],
  },
  control: {
    control: true,
    env: { SANDBOX_CONTROL_VIA_LOOPBACK: "true" },
    setup: (d) => d.s.rules.push(observe),
    steps: [
      ["POST", "/computers", make()],
      ["POST", id("/observe")],
      [
        "POST",
        id("/actions"),
        {
          actions: [
            { kind: "wait", ms: 10 },
            { kind: "scroll", direction: "up" },
          ],
          settleMs: 5,
        },
      ],
      ["POST", id("/actions"), { actions: [{ kind: "scroll", direction: "up", x: 1, y: 2 }] }],
      ["POST", id("/actions"), { actions: [{ kind: "wait", ms: 10 }], observe: false }],
      ({ control }) => {
        control.mode = "error";
      },
      ["POST", id("/observe")],
      ["POST", id("/actions"), { actions: [{ kind: "wait", ms: 10 }] }],
      ({ control }) => {
        control.mode = "drop";
      },
      ["POST", id("/observe")],
      ["POST", id("/actions"), { actions: [{ kind: "wait", ms: 10 }] }],
      ({ control }) => {
        control.mode = "none";
      },
      ["POST", id("/actions"), { actions: [{ kind: "wait", ms: 10 }] }],
      ({ control, d, ids }) => {
        control.mode = "ok";
        d.find(ids[0]).NetworkSettings.Ports["7070/tcp"][0].HostPort = "17071";
      },
      ["POST", id("/actions"), { actions: [{ kind: "wait", ms: 10 }] }],
    ],
  },
  browser: {
    setup: (d) =>
      d.s.rules.push(
        {
          on: "NOTREADY",
          wantStdin: "line",
          out: [[1, '{"ok":false,"error":"CDP not ready yet"}']],
          times: 1,
        },
        {
          on: "REFUSE",
          wantStdin: "line",
          code: 2,
          out: [[1, '{"ok":false,"error":"unknown command","x":1}']],
        },
        { on: "SLOW", wantStdin: "line", code: 124, out: [[1, "{}"]] },
        { on: (a) => a[0] === "sh" && /rakazo-command/.test(a[3] ?? ""), code: 1 },
        { on: "BROKEN", code: 1 },
        { on: "GARBAGE", out: [[1, "not json"]] },
        { on: "HANG", hang: true },
        {
          on: "rakazo-page-browser",
          wantStdin: "line",
          out: [[1, '{"ok":true,"z":1,"a":[1.0,2.5]}']],
        },
      ),
    steps: [
      ["POST", "/computers", make()],
      ["POST", id("/browser"), { command: "snapshot", query: "NOTREADY" }],
      ["POST", id("/browser"), { command: "snapshot", query: "ok" }],
      ["POST", id("/browser"), { command: "navigate", url: " https://a.example/x ", extra: 1 }],
      ["POST", id("/browser"), { command: "navigate", url: "file:///x" }],
      ["POST", id("/browser"), "{"],
      ["POST", id("/browser"), { command: "snapshot", query: "REFUSE" }],
      ["POST", id("/browser"), { command: "snapshot", query: "SLOW" }],
      ["POST", id("/browser"), { command: "act", actions: [{ kind: "click", ref: "SLOW" }] }],
      ["POST", id("/browser"), { command: "act", actions: [{ kind: "click", ref: "BROKEN" }] }],
      [
        "POST",
        id("/browser"),
        {
          command: "act",
          actions: [
            {
              kind: "fill",
              ref: "e",
              text: "fixture",
              origin: "https://a.example",
              field: "password",
            },
            { kind: "upload", ref: "x", paths: ["a"], roots: ["b"] },
            { kind: "pay_token", text: "t", origin: "https://a.example", merchantAccountId: "m" },
          ],
        },
      ],
      [
        "POST",
        id("/browser"),
        {
          command: "hydrate_session",
          connectionId: "c",
          revision: 1,
          sites: [
            {
              siteKey: "k",
              origin: "https://a.example",
              cookies: [{ b: 1 }],
              localStorage: [],
              indexedDB: [],
            },
          ],
          keepOrigins: ["https://b.example"],
          force: true,
        },
      ],
      [
        "POST",
        id("/browser"),
        { command: "purchase_check", points: [{ x: 1, y: 2, z: 3 }], enter: true },
      ],
      [
        "POST",
        id("/browser"),
        { command: "snapshot", query: "HANG" },
        {},
        { leave: 400, wait: 200 },
      ],
      ["POST", "/computers/none/browser", { command: "snapshot" }],
    ],
  },
  resume: {
    unordered: true,
    steps: [
      ["POST", "/computers", make()],
      ["POST", id("/stop")],
      ["POST", "/computers", make()],
      async ({ d, ids }) => {
        const c = d.find(ids[0]);
        d.s.stop(c);
        const n = Object.keys(c.NetworkSettings.Networks)[0];
        d.s.networks.get(n).EnableIPv6 = false;
      },
      ["POST", "/computers", make()],
      ({ d, ids }) => {
        const c = d.find(ids[0]);
        d.s.stop(c);
        const n = Object.keys(c.NetworkSettings.Networks)[0];
        const old = d.s.networks.get(n);
        d.s.networks.delete(n);
        d.s.addNet({ ...old, IPAM: undefined });
      },
      ["POST", "/computers", make()],
      ({ d }) => {
        d.s.images["rakazo/computer:local"] = "sha256:img2";
      },
      ["POST", "/computers", make()],
      ({ d, ids }) => {
        d.s.stop(d.find(ids.at(-1)));
        d.s.fail.push({
          m: "POST",
          p: /connect$/,
          code: 409,
          message: "endpoint already exists",
          times: 1,
        });
      },
      ["POST", id("/stop")],
      ["POST", "/computers", make()],
      ({ d }) =>
        d.s.fail.push({ m: "POST", p: /\/start$/, code: 500, message: "cannot start", times: 1 }),
      ["DELETE", id()],
      ["POST", "/computers", make()],
      ({ d }) =>
        d.s.add("rakazo-bot-bot-1", {
          Image: "rakazo/computer:local",
          Labels: { "rakazo.botId": "bot-1", "rakazo.workspaceId": "space-1" },
          HostConfig: {},
        }),
      ["POST", "/computers", make()],
      ({ d }) =>
        d.s.fail.push({
          m: "POST",
          p: /networks\/create/,
          code: 500,
          message: "could not enable ipv6: ip6tables missing",
          times: 1,
        }),
      ["POST", "/computers", make("bot-2"), other("bot-2")],
      ({ d }) =>
        d.s.fail.push({
          m: "POST",
          p: /networks\/create/,
          code: 500,
          message: "all predefined address pools have been fully subnetted",
          times: 2,
        }),
      ["POST", "/computers", make("bot-3"), other("bot-3")],
    ],
  },
  limit: {
    env: { SANDBOX_MAX_COMPUTERS_PER_SPACE: "1" },
    setup: (d) => {
      d.s.add("old", {
        Image: "rakazo/computer:local",
        Labels: { "rakazo.workspaceId": "space-2" },
      });
    },
    steps: [
      ["POST", "/computers", make()],
      ["POST", "/computers", make("bot-2"), other("bot-2")],
      ["POST", "/computers", make()],
      ["POST", "/computers", make("bot-2", "space-2"), other("bot-2", "space-2")],
    ],
  },
  badlimit: {
    env: { SANDBOX_MAX_COMPUTERS_PER_SPACE: "x" },
    steps: [["POST", "/computers", make()]],
  },
  restricted: {
    env: { SANDBOX_COMPUTER_EGRESS: "restricted", SANDBOX_COMPUTER_DNS: "1.1.1.1,2606:4700::1111" },
    setup: (d) => {
      d.s.addNet({ Name: "rakazo-computer-bot-1", Labels: { "rakazo.botId": "bot-1" } });
    },
    steps: [
      ["GET", "/diagnostics/egress"],
      ["POST", "/computers", make()],
      ["POST", "/computers", make()],
    ],
  },
  missingrules: {
    env: { SANDBOX_COMPUTER_EGRESS: "restricted" },
    setup: (d) => {
      d.s.probe = 3;
    },
    steps: [
      ["GET", "/diagnostics/egress"],
      ["POST", "/computers", make()],
      ({ d }) => {
        d.s.probe = 0;
      },
      ["POST", "/computers", make()],
      ["GET", "/diagnostics/egress"],
    ],
  },
  auto: {
    env: { SANDBOX_COMPUTER_EGRESS: "auto" },
    setup: (d) => {
      d.s.probe = 4;
    },
    steps: [
      ["GET", "/diagnostics/egress"],
      ["POST", "/computers", make()],
    ],
  },
  autodns: {
    env: { SANDBOX_COMPUTER_EGRESS: "auto", SANDBOX_COMPUTER_DNS: "10.0.0.1" },
    setup: (d) => {
      d.s.probe = 5;
    },
    steps: [
      ["GET", "/diagnostics/egress"],
      ["POST", "/computers", make()],
      ({ d }) => {
        d.s.probe = 9;
      },
      ["POST", "/computers", make()],
    ],
  },
  noimage: {
    env: { RAKAZO_COMPUTER_IMAGE: "registry.example/x:1", SANDBOX_COMPUTER_EGRESS: "auto" },
    steps: [
      ["GET", "/diagnostics/egress"],
      ["POST", "/computers", make()],
    ],
  },
  compose: {
    env: { SANDBOX_SCREEN_NETWORK: "isolated", HOSTNAME: "sup" },
    unordered: true,
    settle: 500,
    setup: (d) => {
      const labels = (s) => ({
        "com.docker.compose.project": "p",
        "com.docker.compose.service": s,
      });
      const _base = d.s.addNet({ Name: "p_default" });
      const c = d.s.add(
        "sup",
        { Image: "s", Labels: labels("supervisor"), HostConfig: { NetworkMode: "p_default" } },
        {},
      );
      d.s.start(c);
      const old = d.s.addNet({ Name: "rakazo-computer-old", Labels: { "rakazo.botId": "old" } });
      const w = d.s.add("web", {
        Image: "w",
        Labels: labels("web"),
        HostConfig: { NetworkMode: "p_default" },
      });
      w.NetworkSettings.Networks[old.Name] = { NetworkID: old.Id };
      d.s.start(w);
      d.web = w;
    },
    steps: [
      ["POST", "/computers", make()],
      ["GET", id("/screen"), undefined, {}, { wait: 100 }],
      ["POST", id("/observe")],
      async ({ d }) => {
        d.s.stop(d.web);
        d.s.start(d.web);
        d.s.event(d.web.Id);
        await new Promise((k) => setTimeout(k, 300));
      },
      ["GET", id("/screen"), undefined, {}, { wait: 100 }],
      ["POST", id("/stop")],
      ["POST", "/computers", make()],
      ["GET", id("/screen")],
      ["DELETE", id()],
    ],
  },
  internal: {
    env: {
      SANDBOX_SCREEN_NETWORK: "internal",
      HOSTNAME: "sup",
      SANDBOX_COMPUTER_EGRESS: "restricted",
    },
    setup: (d) => {
      d.s.addNet({ Name: "shared" });
      d.s.start(d.s.add("sup", { Image: "s", HostConfig: { NetworkMode: "shared" } }));
    },
    steps: [
      ["GET", "/diagnostics/egress"],
      ["POST", "/computers", make()],
      ["GET", id("/screen")],
      ["POST", id("/stop")],
      ["DELETE", id()],
    ],
  },
  volume: {
    env: { HOSTNAME: "sup", SANDBOX_COMPUTER_MOUNTS: "/srv/x:/mnt/x:ro" },
    setup: (d) => {
      const c = d.s.add("sup", { Image: "s" });
      c.Mounts = [
        {
          Type: "volume",
          Name: "vol",
          Source: "/var/lib/docker/volumes/vol/_data",
          Destination: home("").replace(/\/homes\/$/, ""),
        },
      ];
      d.s.start(c);
    },
    steps: [
      ["POST", "/computers", make()],
      ["POST", "/computers", make()],
    ],
  },
  oldapi: {
    docker: { api: "1.43" },
    env: { HOSTNAME: "sup" },
    setup: (d) => {
      const c = d.s.add("sup", { Image: "s" });
      c.Mounts = [
        {
          Type: "volume",
          Name: "vol",
          Source: "/var/lib/docker/volumes/vol/_data",
          Destination: home("").replace(/\/homes\/$/, ""),
        },
      ];
      d.s.start(c);
    },
    steps: [["POST", "/computers", make()]],
  },
  leaver: {
    setup: (d) => {
      d.s.delay = 40;
    },
    steps: [
      ["POST", "/computers", make(), {}, { leave: 20, wait: 400 }],
      ["POST", "/computers", make()],
      [
        "POST",
        id("/stop"),
        undefined,
        { "x-rakazo-discard-unsaved": "1" },
        { leave: 20, wait: 400 },
      ],
      ["GET", id()],
    ],
  },
  idle: {
    setup: (d) => {
      d.s.addNet({ Name: "rakazo-computer-gone", Labels: { "rakazo.botId": "gone" } });
    },
    steps: [],
  },
  nostart1: {
    noStart: /Unsupported SANDBOX_SCREEN_NETWORK value: x/,
    env: { SANDBOX_SCREEN_NETWORK: "x" },
    steps: [],
  },
  nostart2: {
    noStart: /RAKAZO_COMPUTER_MEMORY[^|\n]*/,
    env: { RAKAZO_COMPUTER_MEMORY: "lots" },
    steps: [],
  },
  nostart3: {
    noStart: /SANDBOX_SUPERVISOR_TOKEN[^|\n]*/,
    env: { SANDBOX_SUPERVISOR_TOKEN: "short" },
    steps: [],
  },
};
