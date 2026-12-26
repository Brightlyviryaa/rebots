import { createHash } from "node:crypto";
import { Session } from "node:inspector";
import { fileURLToPath } from "node:url";
import type { AnySchema } from "@orpc/contract";
import { getEventIteratorSchemaDetails } from "@orpc/contract";
import { expect, it } from "vitest";
import { appContract } from "./index.js";
import { rustShapes } from "./rust-contract-shapes.js";

// The Rust backend checks every procedure's input and output against `rust/contract/generated`,
// which this writes from the schemas here. Run `vitest -u` on this file after changing a contract;
// a changed rule gets a new name, and the Rust tests name the ones that are not ported yet.

type Internals = { def: Record<string, unknown>; check?: unknown; optin?: string; optout?: string };
type Inner = {
  _zod: Internals & {
    values?: Set<unknown>;
    pattern?: RegExp;
    propValues?: Record<string, Set<unknown>>;
    traits: Set<string>;
    innerType?: Inner;
  };
};
type Fields = Record<string, unknown>;

const inspector = new Session();
const rules: Record<string, string> = {};

function inspect<T>(method: string, params: object): T {
  let answer: T | undefined;
  // In-process sessions answer before `post` returns.
  inspector.post(method, params, (error, result) => {
    if (error) throw error;
    answer = result as T;
  });
  return answer as T;
}

type Remote = { objectId?: string; value?: unknown; type?: string; description?: string };
type Property = { name: string; value?: Remote };

function properties(objectId: string) {
  return inspect<{ result: Property[]; internalProperties?: Property[] }>("Runtime.getProperties", {
    objectId,
    ownProperties: true,
  });
}

/** Hands a function to the inspector. */
function remote(fn: unknown): string {
  const holder = globalThis as { rustContractHeld?: unknown };
  holder.rustContractHeld = fn;
  const { result } = inspect<{ result: Remote }>("Runtime.evaluate", {
    expression: "globalThis.rustContractHeld",
  });
  delete holder.rustContractHeld;
  return result.objectId!;
}

/** Gets a value back from the inspector. */
function local(value: Remote): unknown {
  if (!value.objectId) return value.value;
  const holder = globalThis as { rustContractHeld?: unknown };
  inspect("Runtime.callFunctionOn", {
    objectId: value.objectId,
    functionDeclaration: "function () { globalThis.rustContractHeld = this }",
  });
  const held = holder.rustContractHeld;
  delete holder.rustContractHeld;
  return held;
}

/** The variables a function can see that are not global, the nearest first. */
function visible(fn: unknown): (name: string) => unknown {
  const scopes = properties(remote(fn)).internalProperties?.find(
    ({ name }) => name === "[[Scopes]]",
  );
  const tables = (scopes ? properties(scopes.value!.objectId!).result : [])
    .filter(({ value }) => value?.objectId && value.description !== "Global")
    .map(({ value }) => new Map(properties(value!.objectId!).result.map((one) => [one.name, one])));
  return (name) => {
    const found = tables.find((table) => table.has(name))?.get(name)?.value;
    return found && local(found);
  };
}

/** The rule `superRefine` was given, which only its check function still holds. */
function givenRule(check: unknown): unknown {
  const fn = visible(check)("fn");
  if (typeof fn !== "function") throw new Error(`No rule behind ${String(check)}`);
  return fn;
}

const plainData = (value: unknown): boolean =>
  value === null ||
  ["string", "number", "boolean"].includes(typeof value) ||
  (Array.isArray(value) && value.every(plainData)) ||
  (typeof value === "object" &&
    Object.getPrototypeOf(value) === Object.prototype &&
    Object.values(value).every(plainData));

/**
 * What a rule consists of: its text and that of every function it calls, and the constants they
 * read. The texts name the rule, so a change to any of them asks for the Rust side again.
 */
function parts(fn: unknown, texts: string[], given: Fields, met: Set<unknown>) {
  if (met.has(fn)) return;
  met.add(fn);
  const text = String(fn);
  if (text.includes("[native code]")) return;
  const see = visible(fn);
  const names = new Map<string, unknown>();
  const own = text.replace(
    /\(0,(__vite_ssr_import_\d+__)\.(\w+)\)|(__vite_ssr_import_\d+__)\.(\w+)/g,
    (_, called, callee, read, name) => {
      const from = see(called ?? read) as Fields | undefined;
      names.set(callee ?? name, from?.[callee ?? name]);
      return callee ?? name;
    },
  );
  // Text in quotes and comments only looks up names that do not exist.
  for (const [name] of own.matchAll(/(?<!(?<!\.\.)\.|[\w$])[A-Za-z_$][\w$]*/g))
    if (!names.has(name)) names.set(name, see(name));
  texts.push(own);
  for (const [name, value] of names) {
    if (typeof value === "function") {
      if (!("_zod" in value)) parts(value, texts, given, met);
    } else if (value instanceof RegExp) given[name] = regex(value);
    else if (value instanceof Set || value instanceof Map) given[name] = [...value];
    else if (typeof value === "object" && value && "_zod" in value)
      given[name] = { node: node(value as Inner) };
    else if (plainData(value)) given[name] = value;
    else if (value !== undefined) throw new Error(`Unknown constant ${name}`);
  }
}

function rule(fn: unknown): Fields {
  const texts: string[] = [];
  const given: Fields = {};
  parts(fn, texts, given, new Set());
  const text = texts.join("\n\n");
  const id = createHash("sha256").update(text).digest("hex").slice(0, 10);
  rules[id] = text;
  return { rule: id, ...(Object.keys(given).length ? { given } : {}) };
}

/** A constant message; a message made from the issue would need porting. */
function message(def: Record<string, unknown>): Fields {
  const error = def.error as ((issue: unknown) => unknown) | undefined;
  if (!error) return {};
  const said = [
    { code: "custom", input: undefined },
    { code: "invalid_type", input: "x" },
    { code: "too_big", input: 1 },
  ].map((issue) => error(issue));
  const text = said.map((one) => (typeof one === "string" ? one : (one as Fields)?.message));
  if (new Set(text).size !== 1 || (text[0] !== undefined && typeof text[0] !== "string"))
    throw new Error(`A message depends on its issue: ${String(error)}`);
  return text[0] === undefined ? {} : { message: text[0] };
}

const regex = (pattern: RegExp) => [pattern.source, pattern.flags];

function describeCheck(check: Inner): Fields {
  const { def } = check._zod;
  const common = { ...(def.abort ? { abort: true } : {}), ...message(def) };
  const kind = def.check as string;
  if (def.when && !["min_length", "max_length", "length_equals"].includes(kind))
    throw new Error(`Unknown condition on ${kind}`);
  switch (kind) {
    case "min_length":
      return { check: kind, limit: def.minimum, ...common };
    case "max_length":
      return { check: kind, limit: def.maximum, ...common };
    case "length_equals":
      return { check: kind, limit: def.length, ...common };
    case "greater_than":
    case "less_than":
      return { check: kind, limit: def.value, inclusive: def.inclusive, ...common };
    case "number_format":
      if (def.format !== "safeint") break;
      return { check: "safeint", ...common };
    case "string_format": {
      if (def.format === "starts_with")
        return { check: "starts_with", prefix: def.prefix, ...common };
      if (def.format === "url")
        return {
          check: "url",
          ...(def.normalize ? { normalize: true } : {}),
          ...(def.protocol ? { protocol: regex(def.protocol as RegExp) } : {}),
          ...(def.hostname ? { hostname: regex(def.hostname as RegExp) } : {}),
          ...common,
        };
      if (!["regex", "email", "uuid", "datetime", "date"].includes(def.format as string)) break;
      return {
        check: "pattern",
        format: def.format,
        pattern: regex(def.pattern as RegExp),
        ...common,
      };
    }
    case "overwrite":
      return { check: "overwrite", ...rule(def.tx) };
    case "custom": {
      const params = def.params ? { params: def.params } : {};
      if (def.fn)
        return {
          check: "refine",
          ...rule(def.fn),
          ...(def.path ? { path: def.path } : {}),
          ...params,
          ...common,
        };
      return { check: "super_refine", ...rule(givenRule(check._zod.check)), ...common };
    }
  }
  throw new Error(`Unknown check ${kind} ${String(def.format)}`);
}

const nodes: Fields[] = [];
const seen = new Map<Inner, number>();

const plain = (value: unknown) => (value === undefined ? { undefined: true } : { value });

function node(schema: Inner): number {
  const known = seen.get(schema);
  if (known !== undefined) return known;
  const index = nodes.length;
  seen.set(schema, index);
  const described: Fields = {};
  nodes.push(described);
  const { def, optin, optout, traits } = schema._zod;
  const inner = (key: string) => node(def[key] as Inner);
  const own = (): Fields => {
    switch (def.type) {
      case "string":
        if (def.coerce) break;
        return {};
      case "number":
      case "boolean":
        if (def.coerce) break;
        return {};
      case "null":
      case "any":
      case "unknown":
      case "never":
      case "void":
        return {};
      case "object":
        return {
          shape: Object.entries(def.shape as Record<string, Inner>).map(([key, value]) => [
            key,
            node(value),
          ]),
          ...(def.catchall ? { catchall: inner("catchall") } : {}),
        };
      case "array":
        return { element: inner("element") };
      case "tuple":
        return {
          items: (def.items as Inner[]).map(node),
          ...(def.rest ? { rest: inner("rest") } : {}),
        };
      case "record": {
        const { values } = (def.keyType as Inner)._zod;
        return {
          key: inner("keyType"),
          element: inner("valueType"),
          ...(def.mode ? { mode: def.mode } : {}),
          ...(def.partial ? { partial: true } : {}),
          ...(values ? { keys: [...values] } : {}),
        };
      }
      case "enum":
        return { values: Object.values(def.entries as object) };
      case "literal":
        return { values: (def.values as unknown[]).map(plain) };
      case "union": {
        const options = (def.options as Inner[]).map(node);
        if (!traits.has("$ZodDiscriminatedUnion")) {
          if (traits.has("$ZodXor")) break;
          return { options };
        }
        if (def.unionFallback) break;
        const tag = def.discriminator as string;
        return {
          options,
          discriminator: tag,
          tags: (def.options as Inner[]).map((option) =>
            [...option._zod.propValues![tag]!].map(plain),
          ),
        };
      }
      case "intersection":
        return { left: inner("left"), right: inner("right") };
      case "optional":
        if (traits.has("$ZodExactOptional")) break;
        return { inner: inner("innerType") };
      case "nullable":
      case "nonoptional":
      case "readonly":
        return { inner: inner("innerType") };
      case "default":
      case "prefault":
        return { inner: inner("innerType"), default: plain(def.defaultValue) };
      case "catch": {
        const instead = def.catchValue as (failed: object) => unknown;
        return { inner: inner("innerType"), instead: plain(instead({ issues: [], error: {} })) };
      }
      case "pipe":
        if (traits.has("$ZodCodec")) break;
        return { in: inner("in"), out: inner("out") };
      case "transform":
        return rule(def.transform);
      case "lazy":
        return { inner: node(schema._zod.innerType!) };
      case "template_literal":
        return { pattern: regex(schema._zod.pattern!) };
    }
    throw new Error(`Unknown schema ${String(def.type)} ${[...traits].join(" ")}`);
  };
  Object.assign(described, {
    type: def.type,
    ...own(),
    ...(optin ? { optin } : {}),
    ...(optout ? { optout } : {}),
    ...message(def),
  });
  // A schema such as z.url() is its own first check.
  const checks = [
    ...(traits.has("$ZodCheck") ? [schema] : []),
    ...((def.checks as Inner[] | undefined) ?? []),
  ].map(describeCheck);
  if (checks.length) described.checks = checks;
  return index;
}

type Contract = { "~orpc"?: { inputSchema?: AnySchema; outputSchema?: AnySchema } };

function procedures(router: object, path: string[], into: Record<string, Fields>) {
  const contract = (router as Contract)["~orpc"];
  if (!contract) {
    for (const [key, value] of Object.entries(router)) procedures(value, [...path, key], into);
    return into;
  }
  const { inputSchema, outputSchema } = contract;
  const side = (schema: AnySchema | undefined): unknown => {
    if (!schema) return null;
    if ("_zod" in schema) return node(schema as unknown as Inner);
    // A stream's schema wraps the one its events follow.
    const { yields, returns } = getEventIteratorSchemaDetails(schema)!;
    if (!yields || returns) throw new Error(`Unknown stream ${path.join("/")}`);
    return { events: side(yields) };
  };
  into[path.join("/")] = { input: side(inputSchema), output: side(outputSchema) };
  return into;
}

const file = (name: string) =>
  fileURLToPath(new URL(`../../../rust/contract/generated/${name}`, import.meta.url));

it("matches the contract the Rust backend checks", async () => {
  inspector.connect();
  const all = procedures(appContract, [], {});
  const shapes = Object.entries(rustShapes).map(([name, schema]) => [
    name,
    node(schema as unknown as Inner),
  ]);
  inspector.disconnect();
  const lines = (entries: string[]) => entries.join(",\n");
  const contract = `{"procedures":{\n${lines(
    Object.entries(all).map(([path, sides]) => `${JSON.stringify(path)}:${JSON.stringify(sides)}`),
  )}\n},"shapes":${JSON.stringify(Object.fromEntries(shapes))},"nodes":[\n${lines(nodes.map((one) => JSON.stringify(one)))}\n]}\n`;
  await expect(contract).toMatchFileSnapshot(file("contract.json"));
  const named = Object.fromEntries(Object.entries(rules).sort(([a], [b]) => (a < b ? -1 : 1)));
  await expect(`${JSON.stringify(named, null, 2)}\n`).toMatchFileSnapshot(file("rules.json"));
});
