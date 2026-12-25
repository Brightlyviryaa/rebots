// A Docker daemon in memory: containers, networks and commands behave as the supervisor sees them,
// and every request that changes something is kept in `log`. Scenarios change it through the state
// this returns: `rules` say what a command prints, `fail` which requests go wrong.
import { rmSync } from "node:fs";
import http from "node:http";

const UPGRADED = [
  "HTTP/1.1 101 UPGRADED",
  "Content-Type: application/vnd.docker.raw-stream",
  "Connection: Upgrade",
  "Upgrade: tcp",
  "",
  "",
].join("\r\n");
const FIRST_START = 1_700_000_000_000;
/** Where the comparison answers for a computer's screen and control service. */
const COMPUTER_IP = "127.0.0.2";

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** One piece of a command's output, with Docker's header in front. */
function frame(source, text) {
  const content = Buffer.from(text);
  const header = Buffer.alloc(8);
  header[0] = source;
  header.writeUInt32BE(content.length, 4);
  return Buffer.concat([header, content]);
}

function hasLabels(labels, wanted = []) {
  return wanted.every((filter) => {
    const at = filter.indexOf("=");
    return at < 0 ? filter in labels : labels[filter.slice(0, at)] === filter.slice(at + 1);
  });
}

function readBody(request) {
  return new Promise((done) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => done(Buffer.concat(chunks).toString()));
  });
}

export function fakeDocker(socketPath, { api = "1.52", hostPorts = {} } = {}) {
  let made = 0;
  let starts = 0;
  const containers = new Map();
  const networks = new Map();
  const commands = new Map();
  const watchers = new Set();
  const state = {
    log: [],
    rules: [],
    fail: [],
    networks,
    images: { "rakazo/computer:local": "sha256:img1" },
    probe: 0,
    /** How long every answer takes. */
    delay: 0,
  };
  const newId = (letter) => (++made).toString(16).padStart(4, "0") + letter.repeat(60);
  const container = (ref) =>
    containers.get(ref) ?? [...containers.values()].find(({ Name }) => Name === `/${ref}`);
  const network = (ref) => networks.get(ref) ?? [...networks.values()].find(({ Id }) => Id === ref);
  const endpoint = (net, running) => ({
    NetworkID: net?.Id ?? "",
    IPAddress: running ? COMPUTER_IP : "",
  });

  state.add = (name, options = {}) => {
    const { Image, Env = [], Labels = {}, User = "", HostConfig = {} } = options;
    const mode = HostConfig.NetworkMode;
    const info = {
      Id: newId("c"),
      Name: `/${name}`,
      Image: state.images[Image] ?? Image,
      State: { Running: false, StartedAt: "0001-01-01T00:00:00Z" },
      Config: { Image, Env, Labels, User },
      HostConfig,
      NetworkSettings: {
        Networks: mode ? { [mode]: endpoint(network(mode), false) } : {},
        Ports: {},
      },
      Mounts: [],
    };
    containers.set(info.Id, info);
    return info;
  };
  state.start = (info) => {
    const StartedAt = new Date(FIRST_START + ++starts * 1000).toISOString();
    info.State = { Running: true, StartedAt };
    for (const joined of Object.values(info.NetworkSettings.Networks))
      joined.IPAddress = COMPUTER_IP;
    const ports = Object.entries(info.HostConfig.PortBindings ?? {});
    info.NetworkSettings.Ports = Object.fromEntries(
      ports.map(([port, [{ HostIp }]]) => [port, [{ HostIp, HostPort: hostPorts[port] }]]),
    );
  };
  state.stop = (info) => {
    info.State.Running = false;
    info.NetworkSettings.Ports = {};
  };
  state.addNet = ({ Name, Labels = {}, Options = {}, EnableIPv6 = false, IPAM }) => {
    const subnet = `172.${18 + networks.size}.0`;
    const net = {
      Id: newId("d"),
      Name,
      Labels,
      Options,
      EnableIPv6,
      IPAM: IPAM ?? { Config: [{ Subnet: `${subnet}.0/16`, Gateway: `${subnet}.1` }] },
    };
    networks.set(Name, net);
    return net;
  };
  /** Tells whoever watches that a container started. */
  state.event = (id) => {
    const event = { Type: "container", Action: "start", Actor: { ID: id } };
    for (const watcher of watchers) watcher.write(`${JSON.stringify(event)}\n`);
  };

  const inspected = (net) => {
    const on = [...containers.values()].filter(
      (info) => info.State.Running && info.NetworkSettings.Networks[net.Name],
    );
    return { ...net, Containers: Object.fromEntries(on.map(({ Id, Name }) => [Id, { Name }])) };
  };

  function createContainer(query, body) {
    const name = query.get("name");
    if (name && container(name))
      return [409, { message: "Conflict. The container name is already in use" }];
    const mode = body.HostConfig.NetworkMode;
    if (mode && mode !== "bridge" && !network(mode))
      return [404, { message: `network ${mode} not found` }];
    return [201, { Id: state.add(name ?? "unnamed", body).Id }];
  }

  function onContainer(method, ref, action, query, body) {
    const info = container(ref);
    if (!info) return [404, { message: `No such container: ${ref}` }];
    const running = info.State.Running;
    if (method === "DELETE") {
      if (running && query.get("force") !== "true")
        return [409, { message: "cannot remove running container" }];
      containers.delete(info.Id);
      return [204];
    }
    switch (action) {
      case "json":
        return [200, info];
      case "start": {
        if (running) return [304];
        const names = Object.keys(info.NetworkSettings.Networks);
        if (names.some((name) => name !== "bridge" && !network(name)))
          return [404, { message: "network not found" }];
        state.start(info);
        return [204];
      }
      case "stop":
        if (!running) return [304];
        state.stop(info);
        return [204];
      case "kill":
        if (!running) return [409, { message: "not running" }];
        state.stop(info);
        return [204];
      case "restart":
        state.stop(info);
        state.start(info);
        return [204];
      case "stats": {
        const memory = { usage: 1000, limit: 1000, stats: { inactive_file: 50 } };
        return [200, { pids_stats: { current: 95, limit: 100 }, memory_stats: memory }];
      }
      case "wait":
        return [200, { StatusCode: state.probe }];
      case "exec": {
        if (!running) return [409, { message: "container is not running" }];
        const command = { id: newId("e"), info, options: body, code: 0, stdinEnded: false };
        commands.set(command.id, command);
        return [201, { Id: command.id }];
      }
      default:
        return undefined;
    }
  }

  function onNetwork(method, ref, action, body) {
    const net = network(ref);
    if (!net) return [404, { message: `network ${ref} not found` }];
    if (method === "DELETE") {
      if (Object.keys(inspected(net).Containers).length)
        return [403, { message: "error while removing network: network has active endpoints" }];
      networks.delete(net.Name);
      return [204];
    }
    if (!action) return [200, inspected(net)];
    const info = container(body.Container);
    if (!info) return [404, { message: "No such container" }];
    const joined = info.NetworkSettings.Networks;
    if (action === "connect") {
      if (joined[net.Name]) return [403, { message: "endpoint already exists in network" }];
      joined[net.Name] = endpoint(net, info.State.Running);
      return [200];
    }
    if (!joined[net.Name]) return [404, { message: "container is not connected to network" }];
    delete joined[net.Name];
    return [200];
  }

  function listContainers(query, filters) {
    const shown = [...containers.values()].filter(
      ({ State, Config, NetworkSettings }) =>
        (query.get("all") === "true" || State.Running) &&
        hasLabels(Config.Labels, filters.label) &&
        (filters.network ?? []).every((name) => NetworkSettings.Networks[name]),
    );
    return shown.map(({ Id, Config }) => ({ Id, Image: Config.Image, Labels: Config.Labels }));
  }

  function answer(method, path, query, body) {
    const failing = state.fail.find(
      ({ m, p, times }) => times !== 0 && m === method && p.test(path),
    );
    if (failing) {
      failing.times--;
      return [failing.code, { message: failing.message }];
    }
    const filters = JSON.parse(query.get("filters") ?? "{}");
    const image = path.match(/^\/images\/(.+)\/json$/)?.[1];
    if (image) {
      const Id = state.images[image];
      return Id ? [200, { Id }] : [404, { message: `No such image: ${image}` }];
    }
    switch (path) {
      case "/version":
        return [200, { ApiVersion: api }];
      case "/containers/json":
        return [200, listContainers(query, filters)];
      case "/containers/create":
        return createContainer(query, body);
      case "/networks":
        return [200, [...networks.values()].filter((net) => hasLabels(net.Labels, filters.label))];
      case "/networks/create":
        return networks.has(body.Name)
          ? [409, { message: `network with name ${body.Name} already exists` }]
          : [201, { Id: state.addNet(body).Id }];
    }
    const [, kind, ref, action] = path.match(/^\/(\w+)\/([^/]+)(?:\/(\w+))?$/) ?? [];
    const known =
      kind === "containers"
        ? onContainer(method, decodeURIComponent(ref), action, query, body)
        : kind === "networks"
          ? onNetwork(method, decodeURIComponent(ref), action, body)
          : kind === "exec" && [200, { ExitCode: commands.get(ref).code }];
    return known || [500, { message: `fake: ${method} ${path}` }];
  }

  const server = http.createServer(async (request, response) => {
    const { pathname, searchParams } = new URL(request.url, "http://docker");
    const text = await readBody(request);
    const body = text.startsWith("{") ? JSON.parse(text) : undefined;
    if (request.method !== "GET" || pathname === "/events")
      state.log.push([request.method, request.url, body]);
    if (pathname === "/events") {
      watchers.add(response);
      response.on("close", () => watchers.delete(response));
      response.writeHead(200);
      response.flushHeaders();
      return;
    }
    await sleep(state.delay);
    const [status, content] = answer(request.method, pathname, searchParams, body);
    response.writeHead(status, { "content-type": "application/json" });
    response.end(content && JSON.stringify(content));
  });

  /** Plays the first rule that matches a command. */
  async function run(command, socket, input) {
    socket.write(UPGRADED);
    const { Cmd } = command.options;
    // The supervisor wraps commands with a limit: `timeout … sh -c … <argv>`.
    const argv = Cmd[0] === "timeout" ? Cmd.slice(7) : Cmd;
    const matches = ({ on }) =>
      typeof on === "function" ? on(argv, command) : argv.join("\n").includes(on);
    const rule = state.rules.find((rule) => rule.times !== 0 && matches(rule)) ?? {};
    if (rule.times) rule.times--;
    if (rule.wantStdin) {
      const complete = () =>
        rule.wantStdin === "end" ? command.stdinEnded : input().includes("\n");
      while (!complete()) await sleep(2);
      state.log.push(["STDIN", input().toString("base64")]);
    }
    if (rule.hang) {
      await new Promise((done) => {
        socket.on("close", done);
        socket.on("end", done);
      });
      state.log.push(["HANGUP"]);
      socket.destroy();
      return;
    }
    for (const [source, text, wait = 0] of rule.out ?? []) {
      if (wait) await sleep(wait);
      socket.write(rule.raw ? text : frame(source, text));
    }
    command.code = rule.code ?? 0;
    socket.end();
  }

  // Docker turns the connection of a started command into its input and output.
  server.on("upgrade", (request, socket, head) => {
    const command = commands.get(request.url.split("/")[2]);
    let missing = Number(request.headers["content-length"] ?? 0);
    let input = Buffer.alloc(0);
    let begun = false;
    const take = (chunk) => {
      input = Buffer.concat([input, chunk.subarray(Math.min(missing, chunk.length))]);
      missing -= Math.min(missing, chunk.length);
      if (begun || missing) return;
      begun = true;
      state.log.push([request.method, request.url]);
      void run(command, socket, () => input);
    };
    socket.on("error", () => {});
    socket.on("data", take);
    socket.on("end", () => {
      command.stdinEnded = true;
    });
    take(head);
  });

  rmSync(socketPath, { force: true });
  server.listen(socketPath);
  return {
    s: state,
    find: container,
    close: () => {
      server.close();
      server.closeAllConnections();
    },
  };
}
