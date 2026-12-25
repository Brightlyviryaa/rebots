// Asks TypeScript and Rust when made-up schedules run and how words sort, and prints every
// difference.
//
//   cargo build -p rakazo-core --example routines
//   npx tsx rust/core/parity/routines.mjs rust/target/debug [rounds] [seed]
import { spawnSync } from "node:child_process";

const [built, rounds = "20000", seed = String(Date.now() % 1e9)] = process.argv.slice(2);
if (!built) throw new Error("name cargo's target folder");
const core = new URL("../../../packages/core/src/", import.meta.url).href;
const { calendarOccurrences } = await import(`${core}calendar/occurrences.ts`);
const { cronRunsAfter } = await import(`${core}routines/schedule.ts`);
const adapters = new URL("../../../packages/adapters/src/", import.meta.url).href;
const { changeUserTimezone } = await import(`${adapters}tools/schedule/schedule-timezone.ts`);

let state = Number(seed);
/** A number below `limit`, the same for the same seed. */
function pick(limit) {
  state = (state + 0x6d2b79f5) | 0;
  let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
  mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
  return Math.floor((((mixed ^ (mixed >>> 14)) >>> 0) / 2 ** 32) * limit);
}
const one = (items) => items[pick(items.length)];
const chance = (percent) => pick(100) < percent;

// Zones whose rules changed lately are left out: Node and Rust carry their own releases of them.
const ZONES =
  "UTC|America/New_York|America/Los_Angeles|Europe/London|Asia/Jakarta|Asia/Kolkata|Australia/Lord_Howe|America/Santiago|Africa/Casablanca|Pacific/Apia|Asia/Beirut|+05:30|Mars/Base|".split(
    "|",
  );
const SIZES = { minute: 60, hour: 24, day: 31, month: 12, weekday: 8 };
const ODD =
  "?|L|LW|15W|1W|31W|W|l|1L|5L|1#2|5#5|1#6|0#L|MON|fri-sun|JAN|feb-mar|+1|+|+*|*/0|*/99|/5|5/2|1-|-3|5-1|1--2|#|1#|*L|*,1|1,|,|99|x|1-5/2|1-5#1|*/2#1|2#1#3|@|0x1|1.5|７|**|*5|1*".split(
    "|",
  );
function entry(size, first) {
  const number = () => first + pick(size);
  const kind = pick(20);
  if (kind < 9) return String(number());
  if (kind < 13) return [number(), number()].sort((a, b) => a - b).join("-");
  if (kind < 15) return `*/${1 + pick(size)}`;
  if (kind < 17) return `${[number(), number()].sort((a, b) => a - b).join("-")}/${1 + pick(9)}`;
  return one(ODD);
}
function field(part) {
  const first = part === "day" || part === "month" ? 1 : 0;
  const plain = { minute: 5, hour: 5, day: 45, month: 75, weekday: 50 }[part];
  if (chance(plain)) return "*";
  return Array.from({ length: chance(80) ? 1 : 1 + pick(4) }, () => entry(SIZES[part], first)).join(
    ",",
  );
}
/** Without a colon: croner reads such text as a date, which is no schedule. */
function cron() {
  if (chance(3)) return one(["", "* * * *", "0 0 0 * * *", "@once", "@daily", "a b c d e"]);
  if (chance(8)) return one([`0 0 */${1 + pick(32)} * *`, `0 */${1 + pick(30)} * * *`]);
  const space = chance(95) ? " " : "\u00a0 ";
  return ["minute", "hour", "day", "month", "weekday"].map(field).join(space);
}
/** At most once a day, which is what a calendar shows. */
const daily = () => `${pick(60)} ${pick(24)} ${field("day")} ${field("month")} ${field("weekday")}`;
const DAY = 86_400_000;
const time = (days) => Date.UTC(2024, 0, 1) + pick(days * 1_440) * 60_000 + pick(3) * 500;
const WORDS =
  "a|A|á|b|B|z|Z|ä|ß|ss|é|e|1|10|2| |-|_|(|ñ|n|中|文|日|😀|ı|İ|i|I|'|\u0301|\u200b|ø|o|Ω|я|".split(
    "|",
  );
const word = () => Array.from({ length: pick(5) }, () => one(WORDS)).join("");

function question() {
  if (chance(15)) return { one: word(), two: word() };
  const zone = one(ZONES);
  if (chance(30)) {
    const from = time(1_200);
    return {
      crons: Array.from({ length: chance(70) ? 1 : pick(4) }, () =>
        chance(5) ? " @once" : cron(),
      ),
      zone: zone || "Etc/UTC",
      moved: one(ZONES.filter((other) => other && other !== zone)),
      from,
      next: chance(85) ? from + (pick(100) - 20) * (DAY / 8) + pick(3) * 500 : null,
      ends: chance(30) ? from + pick(200) * (DAY / 4) + pick(1_000) : null,
      active: chance(90),
      watches: chance(5),
    };
  }
  if (chance(50)) return { cron: cron(), zone, from: time(1_200) };
  const from = time(1_200);
  const crons = Array.from({ length: chance(75) ? 1 : pick(4) }, () =>
    chance(85) ? daily() : cron(),
  );
  return {
    crons: chance(5) ? ["@once "] : crons,
    zone,
    from,
    to: from + pick(187 * 24) * 3_600_000,
    next: chance(80) ? from + (pick(400) - 100) * (DAY / 2) : null,
    ends: chance(30) ? from + pick(200) * DAY : null,
    created: from + (pick(60) - 50) * DAY,
  };
}
const date = (at) => (at === null ? null : new Date(at));
/** The clock shows `now` while `ask` runs. */
async function at(now, ask) {
  const real = globalThis.Date;
  globalThis.Date = class extends real {
    constructor(...given) {
      super(...(given.length ? given : [now]));
    }
    static now() {
      return now;
    }
    static [Symbol.hasInstance](value) {
      return value instanceof real;
    }
  };
  try {
    return await ask();
  } finally {
    globalThis.Date = real;
  }
}
/** What a change of zone writes for one routine, whose owner's zone it has. */
async function moved(asked) {
  const routine = {
    id: "r",
    spaceId: "s",
    crons: asked.crons,
    timezone: asked.zone,
    nextRunAt: date(asked.next),
    active: asked.active,
    watch: asked.watches ? {} : null,
    endsAt: date(asked.ends),
  };
  let written = routine;
  const tx = {
    $queryRaw: async () => [{ id: "r" }],
    user: { findUnique: async () => ({ timezone: asked.zone, labs: [] }), update: async () => {} },
    routine: {
      findMany: async () => [routine],
      updateMany: async ({ data }) => {
        written = { ...routine, ...data };
        return { count: 1 };
      },
    },
  };
  const prisma = { $transaction: (work) => work(tx) };
  await at(asked.from, () =>
    changeUserTimezone({ prisma, jobs: { enqueue: async () => {} } }, "u", asked.moved),
  );
  return [written.nextRunAt?.getTime() ?? null, written.endsAt?.getTime() ?? null];
}
function typescript(asked) {
  if (asked.moved !== undefined) return moved(asked);
  if (asked.one !== undefined) return Math.sign(asked.one.localeCompare(asked.two, "en-US"));
  if (asked.to !== undefined) {
    return calendarOccurrences(
      {
        crons: asked.crons,
        timezone: asked.zone,
        active: true,
        nextRunAt: date(asked.next),
        endsAt: date(asked.ends),
        createdAt: date(asked.created),
      },
      date(asked.from),
      date(asked.to),
    ).map((found) => found.startsAt.getTime());
  }
  let runs;
  try {
    runs = cronRunsAfter(asked.cron, asked.zone);
  } catch (error) {
    return error.message;
  }
  let last = asked.from;
  return Array.from({ length: 6 }, () => {
    try {
      last = last === null ? null : runs(date(last)).getTime();
    } catch {
      last = null;
    }
    return last;
  });
}

const questions = Array.from({ length: Number(rounds) }, question);
const input = questions.map((asked) => `${JSON.stringify(asked)}\n`).join("");
const rust = spawnSync(`${built}/examples/routines`, { input, maxBuffer: 1 << 30 });
if (rust.status !== 0) throw new Error(String(rust.stderr));
const answers = String(rust.stdout).split("\n");
let different = 0;
for (const [index, asked] of questions.entries()) {
  if (asked.cron === "@once") continue;
  const expected = JSON.stringify(await typescript(asked));
  if (expected === answers[index]) continue;
  different += 1;
  if (different > 20) continue;
  console.log(`DIFFERENT ${JSON.stringify(asked)}\n  ${expected}\n  ${answers[index]}`);
}
console.log(`${questions.length} questions, ${different} different (seed ${seed})`);
process.exitCode = different ? 1 : 0;
