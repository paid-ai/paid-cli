import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";

const binary = path.join(
  import.meta.dirname,
  "../target/release",
  process.platform === "win32" ? "paid.exe" : "paid",
);

export const cli = (process.env.PAID_CLI?.trim() || binary).split(" ");

export const cliBuilt =
  Boolean(process.env.PAID_CLI?.trim()) || existsSync(binary);

export interface CliParameter {
  readonly name: string;
  readonly in: "path" | "query" | "header" | "cookie";
  readonly required: boolean;
  readonly schemaType: string;
  readonly enumValues: readonly unknown[];
}

export interface CliSchemaField {
  readonly path: string;
  readonly type: string;
  readonly requirement: string;
  readonly enumValues: readonly unknown[];
}

export interface CliOperation {
  readonly api: "v1" | "legacy";
  readonly operationId: string;
  readonly commandName: string;
  readonly flatCommandName: string;
  readonly method: string;
  readonly hasJsonBody: boolean;
  readonly parameters: readonly CliParameter[];
  readonly requestBodySchemaFields: readonly CliSchemaField[];
  readonly dynamicQueryPrefix?: string;
}

export function operations(): CliOperation[] {
  const text = execFileSync(binary, [], {
    env: { ...process.env, PAID_CLI_PRINT_OPERATIONS: "1" },
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  const manifest = JSON.parse(text) as {
    legacy: { operations: CliOperation[] };
    v1: { operations: CliOperation[] };
  };
  return [...manifest.v1.operations, ...manifest.legacy.operations];
}

export function invocationName(operation: CliOperation): string {
  return operation.api === "legacy"
    ? `legacy ${operation.commandName}`
    : operation.commandName;
}

const globalOptions = new Set([
  "api-key",
  "api-version",
  "base-url",
  "beta",
  "env",
  "json",
  "legacy-base-url",
  "org",
  "pretty",
  "region",
  "timeout-ms",
]);

function kebabCase(name: string): string {
  return name
    .replace(/([a-z0-9])([A-Z])/g, "$1-$2")
    .replace(/[_\s]+/g, "-")
    .toLowerCase();
}

export function flagName(name: string): string {
  const flag = kebabCase(name);
  return globalOptions.has(flag) ? `query-${flag}` : flag;
}

export function sendsIdempotencyKey(operation: CliOperation): boolean {
  return (
    operation.api === "v1" &&
    (operation.method === "POST" || operation.method === "PATCH")
  );
}

export type BodyKind = "string" | "number" | "boolean" | "string-list" | "json";

export interface BodyFlag {
  readonly flag: string;
  readonly kind: BodyKind;
  readonly required: boolean;
  readonly enumValues: readonly unknown[];
}

const reserved = new Set([
  "api-key",
  "api-version",
  "base-url",
  "beta",
  "data",
  "env",
  "file",
  "help",
  "idempotency-key",
  "json",
  "legacy-base-url",
  "org",
  "pretty",
  "stdin",
  "timeout-ms",
  "version",
]);

function kindOf(type: string): BodyKind {
  if (type.startsWith("string")) return "string";
  if (type === "integer" || type === "number") return "number";
  if (type === "boolean") return "boolean";
  if (type === "list<string>") return "string-list";
  return "json";
}

export function fieldFlags(operation: CliOperation): BodyFlag[] {
  if (!operation.hasJsonBody) return [];
  const taken = new Set([
    ...operation.parameters.map((parameter) => flagName(parameter.name)),
    ...(operation.dynamicQueryPrefix
      ? [dynamicQueryFlag(operation.dynamicQueryPrefix)]
      : []),
  ]);
  const flags: BodyFlag[] = [];
  for (const field of operation.requestBodySchemaFields) {
    if (/[.[]/.test(field.path)) continue;
    // A body field named like a global option has no flag: -d sets it.
    const flag = kebabCase(field.path);
    if (reserved.has(flag) || taken.has(flag)) continue;
    if (flags.some((item) => item.flag === flag)) continue;
    flags.push({
      flag,
      kind: kindOf(field.type),
      required: field.requirement === "required",
      enumValues: field.enumValues,
    });
  }
  return flags;
}

export function dynamicQueryFlag(prefix: string): string {
  return flagName(prefix.replace(/[_\s]+$/, ""));
}

export function nestedDataPaths(
  operation: CliOperation,
): { path: string; kind: BodyKind }[] {
  return operation.requestBodySchemaFields
    .filter((field) => field.path.includes("."))
    .map((field) => {
      const [head, ...rest] = field.path.split(".");
      return {
        path: `${head}${rest.map((part) => `[${part}]`).join("")}`,
        kind: kindOf(field.type),
      };
    });
}
