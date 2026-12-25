import { createHash } from "node:crypto";
import { DAY, NOW } from "../world.mjs";

const usage = "app_usage.today";
const at = new Date(NOW).toISOString();
const app = { name: "Maps", packageName: "com.example.maps", foregroundMs: 5_000 };
const read = { status: "ok", from: at, to: at, timeZone: "Europe/Berlin", apps: [app] };

export async function seed(world) {
  const device = (name, person, session, extra = {}) =>
    world.insert("user_devices", {
      id: world.id(`device-${name}`),
      userId: world.id(person),
      name,
      platform: "android",
      kind: "mobile",
      sessionId: world.id(`session-${session}`),
      tokenHash: createHash("sha256").update(world.id(name)).digest("hex"),
      ...extra,
    });
  await device("phone", "ann", "ann");
  await device("iphone", "ann", "ann", { platform: "ios" });
  await device("revoked", "ann", "ann", { revokedAt: new Date(NOW) });
  await device("elsewhere", "ann", "unpinned");
  await device("computer", "ann", "ann", { kind: "computer" });
  await device("other", "bob", "bob");
  await device("busy", "bob", "bob");
  const grant = (name, action) =>
    world.insert("device_grants", { deviceId: world.id(`device-${name}`), action });
  await grant("busy", usage);
  await grant("busy", "camera.take");
  await world.bot("device-bot", "bob");
  await world.thread("device-thread", "device-bot");
  await world.run("device-run", "device-bot", "device-thread", "bob", { status: "running" });
  let number = 0;
  const work = async (name, extra = {}, effect = {}) => {
    await world.insert("external_effects", {
      id: world.id(`effect-${name}`),
      spaceId: world.id("home"),
      runId: world.id("device-run"),
      kind: "device",
      idempotencyKey: world.id(name),
      status: "executing",
      request: {},
      updatedAt: new Date(NOW - DAY),
      ...effect,
    });
    await world.insert("device_invocations", {
      id: world.id(`work-${name}`),
      effectId: world.id(`effect-${name}`),
      deviceId: world.id("device-busy"),
      userId: world.id("bob"),
      spaceId: world.id("home"),
      runId: world.id("device-run"),
      action: usage,
      actionVersion: 1,
      input: { app: "Maps" },
      deadline: new Date(NOW + DAY + number++),
      phase: "queued",
      updatedAt: new Date(NOW - DAY),
      ...extra,
    });
  };
  await work("padded", { input: { app: "  Maps  " } });
  await work("empty", { input: {} });
  await work("broken", { input: { app: 5 } });
  await work("newer", { actionVersion: 2 });
  await work("ungranted", { action: "location.read" });
  await work("unknown", { action: "camera.take" });
  await work("late", { deadline: new Date(NOW - DAY) });
  await work("done", { phase: "succeeded" });
  await work("settled", { phase: "claimed" }, { status: "completed", result: { kept: true } });
  await work("overdue", { phase: "claimed", deadline: new Date(NOW - DAY) });
  await work("elsewhere", { deviceId: world.id("device-other"), phase: "claimed" });
  for (const name of ["permission", "unavailable"]) await work(name, { phase: "claimed" });
  await world.owner.query(
    `SELECT graphile_worker.add_job('device.invocation-expire', '{}'::json, run_at => $2, job_key => $1)`,
    [`device.invocation-expire:${world.id("work-padded")}`, new Date(NOW + DAY)],
  );
}

const step = (call, phone, as, input = {}, extra = {}) => ({
  call: `devices/${call}`,
  name: `${call} ${phone} ${JSON.stringify(input).slice(0, 90)}`,
  as,
  input: (world) => ({
    ...input,
    ...(input.invocationId && { invocationId: world.id(input.invocationId) }),
    deviceToken: world.id(phone),
  }),
  ...extra,
});
const grant = (phone, granted, as = "ann") => step("grant", phone, as, { action: usage, granted });
const answer = (work, result, phone = "busy", as = "bob") =>
  step("result", phone, as, { invocationId: `work-${work}`, result });

export const steps = [
  ...["phone", "iphone", "revoked", "elsewhere", "computer", "other", "nothing"].map((phone) =>
    step("phone", phone, "ann"),
  ),
  step("phone", "elsewhere", "unpinned", {}, { native: false }),
  step("phone", "busy", "bob"),
  { call: "devices/phone", as: "ann", input: { deviceToken: "" } },
  grant("phone", true),
  grant("phone", true),
  step("phone", "phone", "ann"),
  grant("phone", false),
  grant("phone", false),
  grant("iphone", true),
  grant("iphone", false),
  grant("revoked", true),
  step("grant", "phone", "ann", { action: "camera.take", granted: true }),
  step("claim", "phone", "ann"),
  step("claim", "other", "ann"),
  answer("padded", read),
  step("claim", "busy", "bob"),
  step("claim", "busy", "bob"),
  answer("padded", { ...read, apps: [{ ...app, foregroundMs: -1 }] }),
  answer("padded", { ...read, more: 1 }),
  answer("padded", undefined),
  answer("padded", read, "other"),
  answer("padded", read, "busy", "ann"),
  answer("padded", read),
  answer("padded", read),
  answer("permission", { status: "permission_required" }),
  answer("unavailable", { status: "unavailable" }),
  ...["settled", "overdue", "elsewhere", "newer", "done", "missing"].map((work) =>
    answer(work, read),
  ),
  step(
    "phone",
    "busy",
    "bob",
    {},
    {
      name: "the backup job is taken back",
      before: async (world) => {
        const key = `device.invocation-expire:${world.id("work-padded")}`;
        const sql = "SELECT 1 FROM graphile_worker._private_jobs WHERE key = $1";
        if ((await world.owner.query(sql, [key])).rowCount) throw new Error(`${key} still waits`);
      },
    },
  ),
];
export const tables = ["device_invocations", "external_effects", "security_events", "audit_events"];
