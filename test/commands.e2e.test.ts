import { execFile } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { createServer, type IncomingMessage, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  cli,
  cliBuilt,
  dynamicQueryFlag,
  fieldFlags,
  flagName,
  invocationName,
  nestedDataPaths,
  operations,
  sendsIdempotencyKey,
  type BodyKind,
  type CliOperation,
} from "./harness.js";

interface Recorded {
  readonly method: string;
  readonly url: string;
  readonly headers: Record<string, string>;
  readonly body: string;
}

interface RunResult {
  readonly exit: number;
  readonly stdout: string;
  readonly stderr: string;
  readonly requests: readonly Recorded[];
}

const clientHeaders = new Set([
  "host",
  "connection",
  "user-agent",
  "accept-encoding",
  "accept-language",
  "sec-fetch-mode",
  "content-length",
  "transfer-encoding",
]);
const uuid =
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

const trickyJson =
  '{"id":"obj_1","amount":10.0,"big":12345678901234567890,"tiny":1e-7,"huge":1e21,"neg":-0.0,' +
  '"text":"é ✓ \\u0001 \\"q\\" \\/","b":{"10":1,"2":2,"a":[],"z":{}},"list":[1.50,true,null]}';

const responses = new Map<string, string>();

function respond(request: IncomingMessage, url: string) {
  const chosen = responses.get(request.headers.authorization ?? "");
  if (chosen !== undefined) {
    return {
      status: 200,
      headers: { "content-type": "application/json" },
      body: chosen,
    };
  }
  if (url.includes("missing_")) {
    return {
      status: 404,
      headers: { "content-type": "application/json", "x-request-id": "req_1" },
      body: '{"code":"NOT_FOUND","message":"No such thing"}',
    };
  }
  if (url.includes("broken_")) {
    return {
      status: 503,
      headers: { "content-type": "text/plain", "x-request-id": "req_2" },
      body: "upstream unavailable",
    };
  }
  if (url.includes("text_")) {
    return {
      status: 200,
      headers: { "content-type": "text/plain" },
      body: "plain text",
    };
  }
  if (url.includes("empty_")) {
    return { status: 204, headers: {}, body: "" };
  }
  return {
    status: request.method === "POST" ? 201 : 200,
    headers: { "content-type": "application/json; charset=utf-8" },
    body: trickyJson,
  };
}

let server: Server;
let origin = "";
const recorded = new Map<string, Recorded[]>();

function startServer(): Promise<void> {
  server = createServer((request, response) => {
    const chunks: Buffer[] = [];
    request.on("data", (chunk: Buffer) => chunks.push(chunk));
    request.on("end", () => {
      const url = request.url ?? "";
      const headers: Record<string, string> = {};
      for (const [name, value] of Object.entries(request.headers)) {
        if (clientHeaders.has(name) || value === undefined) continue;
        const text = Array.isArray(value) ? value.join(", ") : value;
        headers[name] =
          name === "idempotency-key" && uuid.test(text) ? "<uuid>" : text;
      }
      const run = headers.authorization ?? "";
      const list = recorded.get(run) ?? [];
      list.push({
        method: request.method ?? "",
        url,
        headers,
        body: Buffer.concat(chunks).toString("utf8"),
      });
      recorded.set(run, list);
      const answer = respond(request, url);
      response.writeHead(answer.status, answer.headers);
      response.end(answer.body);
    });
  });
  return new Promise((resolve) =>
    server.listen(0, "127.0.0.1", () => {
      origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
      resolve();
    }),
  );
}

let runCount = 0;
const workDir = mkdtempSync(path.join(os.tmpdir(), "paid-cli-e2e-"));

function runCli(
  args: readonly string[],
  env: Record<string, string>,
  key: string,
): Promise<RunResult> {
  const [file, ...prefix] = cli;
  return new Promise((resolve) => {
    execFile(
      file!,
      [...prefix, ...args],
      {
        env: {
          PATH: process.env.PATH ?? "",
          HOME: workDir,
          PAID_CONFIG: path.join(workDir, "none.json"),
          NO_COLOR: "1",
          ...env,
        },
        timeout: 20_000,
      },
      (error, stdout, stderr) => {
        const exit =
          error && typeof error.code === "number" ? error.code : error ? -1 : 0;
        resolve({
          exit,
          stdout,
          stderr,
          requests: recorded.get(`Bearer ${key}`) ?? [],
        });
      },
    );
  });
}

function normalize(text: string, key?: string): string {
  const out = text.replaceAll(origin, "<origin>").replaceAll(workDir, "<tmp>");
  return key ? out.replaceAll(key, "<key>") : out;
}

async function run(
  args: readonly string[],
  env: Record<string, string> = {},
  response?: unknown,
): Promise<RunResult> {
  const key = `key_${++runCount}`;
  if (response !== undefined)
    responses.set(`Bearer ${key}`, JSON.stringify(response));
  const result = await runCli(
    [
      "--api-key",
      key,
      "--base-url",
      origin,
      "--legacy-base-url",
      `${origin}/api/v2`,
      ...args,
    ],
    env,
    key,
  );
  return {
    ...result,
    stdout: normalize(result.stdout, key),
    stderr: normalize(result.stderr, key),
    requests: result.requests.map((request) => ({
      ...request,
      body: normalize(request.body, key),
      headers: Object.fromEntries(
        Object.entries(request.headers).map(([name, value]) => [
          name,
          normalize(value, key),
        ]),
      ),
    })),
  };
}

function sampleValue(
  kind: BodyKind | "param",
  enumValues: readonly unknown[],
  name: string,
): string {
  if (enumValues.length > 0) return String(enumValues[0]);
  switch (kind) {
    case "number":
      return "42.50";
    case "boolean":
      return "false";
    case "json":
      return '{"k":"v","n":1.0}';
    default:
      return `v_${name}`;
  }
}

interface Scenario {
  readonly name: string;
  readonly args: readonly string[];
}

function scenarios(operation: CliOperation): Scenario[] {
  const words = invocationName(operation).split(" ");
  const parameters = operation.parameters.filter(
    (parameter) =>
      operation.api !== "v1" ||
      parameter.in !== "header" ||
      !["paid-version", "paid-beta", "idempotency-key"].includes(
        parameter.name.toLowerCase(),
      ),
  );
  const pathParameters = parameters.filter(
    (parameter) => parameter.in === "path",
  );
  const positional =
    pathParameters.length === 1 ? pathParameters[0] : undefined;
  const flags = fieldFlags(operation);
  const paramArgs = (all: boolean, id: string) =>
    parameters.flatMap((parameter) => {
      if (parameter === positional) return [];
      if (!all && !parameter.required) return [];
      if (parameter.in === "query" && parameter.schemaType === "object") {
        return [`--${flagName(parameter.name)}`, `key=v_${parameter.name}`];
      }
      const value =
        parameter.in === "path"
          ? `${id}_${parameter.name}`
          : sampleValue("param", parameter.enumValues, parameter.name);
      return [`--${flagName(parameter.name)}`, value];
    });
  const bodyArgs = (all: boolean) =>
    flags.flatMap((flag) => {
      if (!all && !flag.required) return [];
      const value = sampleValue(flag.kind, flag.enumValues, flag.flag);
      if (flag.kind === "string-list") {
        return [`--${flag.flag}`, "a b", `--${flag.flag}`, "c"];
      }
      return [`--${flag.flag}`, value];
    });
  const id = (prefix: string) => (positional ? [`${prefix}_1`] : []);
  const nested = nestedDataPaths(operation)[0];
  const list: Scenario[] = [
    {
      name: "required",
      args: [
        ...words,
        ...id("id"),
        ...paramArgs(false, "id"),
        ...bodyArgs(false),
      ],
    },
    {
      name: "everything",
      args: [
        ...words,
        ...id("id"),
        ...paramArgs(true, "id"),
        ...bodyArgs(true),
        ...(sendsIdempotencyKey(operation)
          ? ["--idempotency-key", "idem_1"]
          : []),
        ...(operation.dynamicQueryPrefix
          ? [
              `--${dynamicQueryFlag(operation.dynamicQueryPrefix)}`,
              "region=eu=west",
              `--${dynamicQueryFlag(operation.dynamicQueryPrefix)}`,
              "tier=gold",
            ]
          : []),
        ...(nested
          ? ["-d", `${nested.path}=${nested.kind === "boolean" ? "true" : "7"}`]
          : []),
      ],
    },
    { name: "help", args: [...words, "--help"] },
    { name: "nothing", args: words },
    {
      name: "not found, --json",
      args: [
        "--json",
        ...words,
        ...id("missing"),
        ...paramArgs(false, "missing"),
        ...bodyArgs(false),
      ],
    },
  ];
  if (operation.hasJsonBody) {
    list.push({
      name: "shorthand and -d",
      args: [
        ...words,
        ...id("id"),
        ...paramArgs(false, "id"),
        ...bodyArgs(false),
        "extra.flag=true",
        "-d",
        "meta[tags][]=x",
        "-d",
        "meta.count=3",
      ],
    });
  }
  if (operation.api === "v1") {
    list.push({
      name: "betas and version",
      args: [
        "--beta",
        "widgets=v2",
        "--api-version",
        "2026-01-01",
        ...words,
        ...id("id"),
        ...paramArgs(false, "id"),
        ...bodyArgs(false),
      ],
    });
  }
  return list;
}

describe.skipIf(!cliBuilt)("the CLI's commands", () => {
  if (cliBuilt) commands();
  else it("needs the CLI built: cargo build --release", () => undefined);
});

function commands(): void {
  const all = operations();

  beforeAll(startServer);
  afterAll(() => server?.close());

  it("has the help it had", async () => {
    for (const args of [["--help"], ["legacy", "--help"], []]) {
      expect(await run(args)).toMatchSnapshot(args.join(" ") || "no command");
    }
  });

  it.concurrent.for(
    all.map((operation) => [invocationName(operation), operation] as const),
  )("paid %s", { timeout: 120_000 }, async ([, operation], { expect }) => {
    for (const scenario of scenarios(operation)) {
      const result = await run(scenario.args);
      expect(result).toMatchSnapshot(scenario.name);
      if (scenario.name === "required" || scenario.name === "everything") {
        expect(
          result.requests,
          `${scenario.name}: ${result.stderr}`,
        ).toHaveLength(1);
      }
    }
  });

  const firstWithId = all.find(
    (operation) =>
      operation.api === "legacy" &&
      operation.method === "GET" &&
      operation.parameters.filter((parameter) => parameter.in === "path")
        .length === 1,
  )!;
  const words = invocationName(firstWithId).split(" ");

  it.each([
    ["a text response", [...words, "text_1"]],
    ["an empty response", [...words, "empty_1"]],
    ["a 404, for a person's terminal (piped here)", [...words, "missing_1"]],
    ["a 503 with a text body, --json", ["--json", ...words, "broken_1"]],
    [
      "a deprecated top-level name",
      [...firstWithId.commandName.split(" "), "id_1"],
    ],
    ["a deprecated flat name", [firstWithId.flatCommandName, "id_1"]],
    [
      "a flag and a positional that disagree",
      [
        ...words,
        "id_1",
        `--${flagName(firstWithId.parameters.find((p) => p.in === "path")!.name)}`,
        "id_2",
      ],
    ],
    [
      "an unreachable API",
      ["--legacy-base-url", "http://127.0.0.1:59999/api/v2", ...words, "id_1"],
    ],
    ["a bad --timeout-ms", ["--timeout-ms", "0", ...words, "id_1"]],
    ["an unknown command", ["bogus"]],
    ["an unknown option", [...words, "--bogus"]],
    ["too many arguments", [...words, "a", "b"]],
    ["a describe", ["describe", ...words]],
  ])("%s", async (_name, args) => {
    expect(await run(args)).toMatchSnapshot();
  });

  it("reads the body from a file", async () => {
    const create = all.find(
      (operation) =>
        operation.api === "legacy" &&
        operation.method === "POST" &&
        operation.hasJsonBody,
    )!;
    const file = path.join(workDir, "body.json");
    writeFileSync(file, '{"from":"file","n":2.0}');
    const result = await run([
      ...invocationName(create).split(" "),
      ...(create.parameters.some((p) => p.in === "path") ? ["id_1"] : []),
      "--file",
      file,
      "-d",
      "added=1",
    ]);
    expect(result).toMatchSnapshot();
  });

  async function withConfig(
    args: readonly string[],
    config: unknown,
    env: Record<string, string> = {},
  ): Promise<RunResult> {
    const file = path.join(workDir, `config-${++runCount}.json`);
    writeFileSync(file, JSON.stringify(config));
    recorded.clear();
    const result = await runCli(args, { PAID_CONFIG: file, ...env }, "");
    return {
      ...result,
      requests: [...recorded.values()].flat(),
      stdout: normalize(result.stdout),
      stderr: normalize(result.stderr.replaceAll(file, "<config>")),
    };
  }

  const profiles = () => ({
    active_environment: "sandbox",
    environments: {
      sandbox: {
        name: "sandbox",
        type: "Sandbox",
        api_key: "profile_key",
        endpoint: `${origin}/api/v2`,
        datedEndpoint: origin,
      },
      production: {
        name: "production",
        type: "Production",
        endpoint: "https://api.example.test/api/v2",
      },
      signedIn: {
        name: "signedIn",
        endpoint: `${origin}/api/v2`,
        login: {
          issuer: origin,
          resource: origin,
          access_token: "user_token",
          expires_at: Math.floor(Date.now() / 1000) + 3600,
          organization_id: "org_saved",
        },
      },
    },
  });

  it.each([
    ["the active profile", ["profile"], {}],
    ["another profile, by --env", ["--env", "production", "profile"], {}],
    ["an unknown profile", ["profile"], { PAID_ENV: "nope" }],
    [
      "PAID_BASE_URL over the profile",
      ["profile"],
      { PAID_BASE_URL: "https://env.example.test" },
    ],
    ["the profile's API key", [...words, "id_1"], {}],
    [
      "PAID_API_KEY over the profile's",
      [...words, "id_1"],
      { PAID_API_KEY: "env_key" },
    ],
    [
      "a saved sign-in and its organization",
      ["--env", "signedIn", ...words, "id_1"],
      {},
    ],
    [
      "--org over the saved organization",
      ["--env", "signedIn", "--org", "org_flag", ...words, "id_1"],
      {},
    ],
    [
      "PAID_ORG",
      ["--env", "signedIn", ...words, "id_1"],
      { PAID_ORG: "org_env" },
    ],
    ["no credential", ["--env", "production", ...words, "id_1"], {}],
  ])("%s", async (name, args, env) => {
    const result = await withConfig(args, profiles(), env);
    expect(result).toMatchSnapshot();
    const reachesApi = args.includes("id_1") && name !== "no credential";
    expect(result.requests).toHaveLength(reachesApi ? 1 : 0);
  });

  it("works with no config file at all", async () => {
    const result = await run(["profile"], {
      PAID_CONFIG: path.join(workDir, "missing.json"),
    });
    expect(result).toMatchSnapshot();
  });

  const rows = [
    {
      id: "cus_1",
      name: "Acme   Corp\nLtd",
      status: "active",
      amountDue: 123450,
      currency: "USD",
      createdAt: "2026-12-01T15:58:00Z",
      dueDate: "2026-12-31",
      externalId: "ext_1",
      tags: ["a", "b"],
      address: { line1: "1 Main St", city: "Denver" },
    },
    {
      id: "cus_2_with_a_much_longer_identifier_than_usual",
      name: "Globex, a company with a name long enough to need truncating",
      status: "past_due",
      amountDue: -5,
      currency: "CHF",
      currencyDecimals: 3,
      createdAt: "2026-02-30T07:05:00",
      dueDate: null,
      externalId: "",
      tags: [],
      address: {},
    },
  ];
  const record = {
    ...rows[0],
    vatNumber: "GB123",
    apiUrl: "https://example.test",
    count: 1234567.89123,
    enabled: false,
    nested: { a: { b: 1 } },
    meta: { plan: "pro", seats: 3, owner: null },
    startedAt: "2026-12-01T00:00:00.000Z",
    weird: "2026-13-01",
  };

  it.each([
    [
      "a page of rows",
      { data: rows, pagination: { offset: 20, total: 1234, hasMore: true } },
      {},
    ],
    ["a bare list", rows, {}],
    ["an empty list", { data: [] }, {}],
    ["a list that isn't rows", [1, "two", null], {}],
    ["one record", record, {}],
    ["one record, narrow", record, { COLUMNS: "40" }],
    ["rows, narrow", { data: rows }, { COLUMNS: "50" }],
    ["rows, very narrow", { data: rows }, { COLUMNS: "12" }],
    [
      "an unfamiliar shape",
      [{ alpha: 1, beta: "x", gamma: true, delta: 2.5, epsilon: "e", zeta: 9 }],
      {},
    ],
    ["an empty object", {}, {}],
    ["a string", "just text", {}],
  ])("--pretty: %s", async (_name, response, env) => {
    for (const command of [
      ["legacy", "customer", "list"],
      words.concat("id_1"),
    ]) {
      const result = await run(
        ["-p", ...command],
        { TZ: "America/New_York", ...env },
        response,
      );
      expect(result).toMatchSnapshot(command.join(" "));
    }
  });
}
