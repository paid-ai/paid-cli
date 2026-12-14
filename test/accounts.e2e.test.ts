import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  utimesSync,
  writeFileSync,
  rmSync,
} from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

import { cli, cliBuilt } from "./harness.js";

const cliCommand = cli.join(" ");

interface Recorded {
  readonly method: string;
  readonly path: string;
  readonly body: Record<string, string> | string;
  readonly authorization?: string;
}

interface Mode {
  noOAuth?: boolean;
  noDevice?: boolean;
  noRevocation?: boolean;
  cliConfig?: { resource?: string; signedInUrl?: string } | "missing";
}

const organizations: Record<string, object[]> = {
  tok_one: [{ id: "org_a", name: "Acme", role: "ADMIN" }],
  tok_many: [
    { id: "org_a", name: "Acme", role: "ADMIN" },
    { id: "org_b", name: "Globex Industries", role: "MEMBER" },
  ],
  tok_none: [],
  tok_eu: [{ id: "org_eu", name: "Acme EU", role: "ADMIN" }],
  tok_dupe: [
    { id: "org_a", name: "Acme", role: "ADMIN" },
    { id: "org_c", name: "acme", role: "VIEWER" },
  ],
  tok_sandbox: [
    { id: "org_live", name: "Paid", role: "ADMIN", mode: "live" },
    { id: "org_test", name: "Paid", role: "ADMIN", mode: "test" },
    { id: "org_x", name: "Solo", role: "MEMBER", mode: "test" },
  ],
};

let server: Server;
let origin = "";
let mode: Mode = {};
let recorded: Recorded[] = [];
let challenges = new Map<string, string>();
let usedRefreshTokens = new Set<string>();
let devicePolls = 0;

function json(
  response: import("node:http").ServerResponse,
  status: number,
  body: unknown,
) {
  response.writeHead(status, { "content-type": "application/json" });
  response.end(JSON.stringify(body));
}

let euServer: Server;
let euOrigin = "";
let regionsHit: string[] = [];

function startServer(): Promise<void> {
  server = createServer(handler(() => origin, "us"));
  euServer = createServer(handler(() => euOrigin, "eu"));
  const listen = (on: Server) =>
    new Promise<string>((resolve) =>
      on.listen(0, "127.0.0.1", () =>
        resolve(`http://127.0.0.1:${(on.address() as AddressInfo).port}`),
      ),
    );
  return Promise.all([listen(server), listen(euServer)]).then(([us, eu]) => {
    origin = us;
    euOrigin = eu;
  });
}

function handler(
  here: () => string,
  region: string,
): Parameters<typeof createServer>[1] {
  return (request, response) => {
    const origin = here();
    const chunks: Buffer[] = [];
    request.on("data", (chunk: Buffer) => chunks.push(chunk));
    request.on("end", () => {
      regionsHit.push(region);
      const url = new URL(request.url ?? "/", origin);
      const text = Buffer.concat(chunks).toString("utf8");
      const form = Object.fromEntries(new URLSearchParams(text));
      const isForm = request.headers["content-type"]?.includes(
        "x-www-form-urlencoded",
      );
      recorded.push({
        method: request.method ?? "",
        path: url.pathname,
        body: isForm ? form : text,
        authorization: request.headers.authorization,
      });
      const bearer =
        request.headers.authorization?.replace(/^Bearer /, "") ?? "";

      switch (url.pathname) {
        case "/.well-known/oauth-authorization-server":
          if (mode.noOAuth) return json(response, 404, { error: "not_found" });
          return json(response, 200, {
            issuer: origin,
            authorization_endpoint: `${origin}/oauth2/authorize`,
            token_endpoint: `${origin}/oauth2/token`,
            ...(mode.noDevice
              ? {}
              : {
                  device_authorization_endpoint: `${origin}/oauth2/device-authorization`,
                }),
            ...(mode.noRevocation
              ? {}
              : { revocation_endpoint: `${origin}/oauth2/revoke` }),
          });
        case "/api/identity/cli/config":
          if (mode.cliConfig === "missing") return json(response, 404, {});
          return json(
            response,
            200,
            mode.cliConfig ?? { resource: `${origin}/cli` },
          );
        case "/api/identity/cli/account": {
          if (bearer === "tok_expired")
            return json(response, 401, { error: "invalid_token" });
          const orgs = organizations[bearer] ?? organizations.tok_many;
          return json(response, 200, {
            user: {
              id: "usr_1",
              email: bearer === "tok_one" ? null : "user@example.test",
              name: "Will",
            },
            organizations: orgs,
          });
        }
        case "/oauth2/device-authorization":
          return json(response, 200, {
            device_code: "dev_1",
            user_code: "ABCD2345",
            verification_uri: `${origin}/device`,
            verification_uri_complete: `${origin}/device?user_code=ABCD2345`,
            expires_in: 600,
            interval: 0,
          });
        case "/oauth2/revoke":
          if (form.token === "refresh_revoked") {
            return json(response, 400, {
              error: "invalid_request",
              error_description: "Token was revoked",
            });
          }
          return json(response, 200, {});
        case "/oauth2/token":
          return token(form, response);
        default:
          return json(response, 200, {
            path: url.pathname,
            token: bearer,
            organization: request.headers["x-paid-organization-id"] ?? null,
          });
      }
    });
  };
}

function token(
  form: Record<string, string>,
  response: import("node:http").ServerResponse,
) {
  const tokens = (access: string, refresh?: string, scope = true) => ({
    access_token: access,
    token_type: "Bearer",
    expires_in: 3600,
    ...(refresh ? { refresh_token: refresh } : {}),
    ...(scope ? { scope: "openid profile email offline_access paid:cli" } : {}),
  });
  switch (form.grant_type) {
    case "authorization_code": {
      const challenge = challenges.get(form.redirect_uri ?? "");
      const verified =
        challenge ===
        createHash("sha256")
          .update(form.code_verifier ?? "")
          .digest("base64url");
      if (!verified)
        return json(response, 400, {
          error: "invalid_grant",
          error_description: "PKCE check failed",
        });
      if (form.code === "code_bad")
        return json(response, 400, { error: "invalid_grant" });
      return json(
        response,
        200,
        tokens(`tok_${form.code?.replace(/^code_/, "")}`, "refresh_ok"),
      );
    }
    case "urn:ietf:params:oauth:grant-type:device_code":
      devicePolls += 1;
      if (devicePolls < 2)
        return json(response, 400, { error: "authorization_pending" });
      if (devicePolls === 2)
        return json(response, 400, { error: "authorization_pending" });
      return json(response, 200, tokens("tok_many", "refresh_ok"));
    case "refresh_token": {
      const refresh = form.refresh_token ?? "";
      if (refresh === "refresh_bad" || usedRefreshTokens.has(refresh)) {
        return json(response, 400, { error: "invalid_grant" });
      }
      usedRefreshTokens.add(refresh);
      return json(response, 200, tokens("tok_many", "refresh_2", false));
    }
    default:
      return json(response, 400, { error: "unsupported_grant_type" });
  }
}

const workDir = mkdtempSync(path.join(os.tmpdir(), "paid-parity-accounts-"));
let runCount = 0;

interface Browser {
  readonly callback: (authorize: URL) => Record<string, string>;
}

interface FlowResult {
  readonly exit: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly requests: readonly unknown[];
  readonly config: unknown;
  readonly lockLeft: boolean;
  readonly callback?: { status: number; location: string | null; body: string };
}

const hour = 3600;
const now = () => Math.floor(Date.now() / 1000);

function runFlow(
  command: string,
  args: readonly string[],
  options: {
    readonly config?: unknown;
    readonly env?: Record<string, string>;
    readonly browser?: Browser;
    readonly mode?: Mode;
    readonly configFile?: string;
    readonly keepState?: boolean;
    readonly stdin?: string;
  } = {},
): Promise<FlowResult> {
  const file =
    options.configFile ?? path.join(workDir, `config-${++runCount}.json`);
  if (options.config !== undefined && !options.configFile) {
    writeFileSync(file, JSON.stringify(options.config, null, 2));
  }
  if (!options.keepState) {
    mode = options.mode ?? {};
    recorded = [];
    regionsHit = [];
    challenges = new Map();
    usedRefreshTokens = new Set();
    devicePolls = 0;
  }
  const [bin, ...prefix] = command.split(" ");
  return new Promise((resolve) => {
    const child = spawn(bin!, [...prefix, ...args], {
      env: {
        PATH: process.env.PATH ?? "",
        HOME: workDir,
        PAID_CONFIG: file,
        NO_COLOR: "1",
        DISPLAY: ":0",
        PAID_NO_BROWSER: "1",
        ...options.env,
      },
    });
    let stdout = "";
    let stderr = "";
    let callback: FlowResult["callback"];
    let browsing: Promise<void> | undefined;
    child.stdout.on("data", (chunk: Buffer) => {
      stdout += chunk.toString("utf8");
      const match = /http:\/\/127\.0\.0\.1:\d+\/oauth2\/authorize\?\S+/.exec(
        stdout,
      );
      if (match && options.browser && !browsing) {
        const authorize = new URL(match[0]);
        const redirect = authorize.searchParams.get("redirect_uri")!;
        challenges.set(
          redirect,
          authorize.searchParams.get("code_challenge") ?? "",
        );
        const query = new URLSearchParams(options.browser.callback(authorize));
        browsing = fetch(`${redirect}?${query}`, { redirect: "manual" }).then(
          async (answer) => {
            callback = {
              status: answer.status,
              location: answer.headers.get("location"),
              body: await answer.text(),
            };
          },
        );
      }
    });
    child.stderr.on(
      "data",
      (chunk: Buffer) => (stderr += chunk.toString("utf8")),
    );
    if (options.stdin !== undefined) child.stdin.end(options.stdin);
    else child.stdin.end();
    child.on("close", async (code) => {
      await browsing;
      const saved = existsSync(file) ? readFileSync(file, "utf8") : undefined;
      resolve({
        exit: code,
        stdout: normalize(stdout, file),
        stderr: normalize(stderr, file),
        requests: recorded.map((request) => normalizeRequest(request)),
        config: saved === undefined ? undefined : normalizeConfig(saved),
        lockLeft: existsSync(`${file}.lock`),
        callback,
      });
    });
  });
}

function normalize(text: string, file: string): string {
  return text
    .replaceAll(file, "<config>")
    .replace(
      /http:\/\/127\.0\.0\.1:\d+\/oauth2\/authorize\?\S+/g,
      "<authorize-url>",
    )
    .replace(/(Pairing code\s+)[A-Z0-9]{4}-[A-Z0-9]{4}/g, "$1<pairing>")
    .replace(port(euOrigin), "<eu-origin>")
    .replace(port(new URL(euOrigin).host), "<eu-host>")
    .replaceAll(origin, "<origin>")
    .replaceAll(new URL(origin).host, "<host>");
}

function port(text: string): RegExp {
  return new RegExp(`${text.replace(/[.:/]/g, "\\$&")}(?!\\d)`, "g");
}

function normalizeRequest(request: Recorded): unknown {
  const body =
    typeof request.body === "string"
      ? request.body
      : Object.fromEntries(
          Object.entries(request.body).map(([key, value]) => [
            key,
            ["code_verifier", "state"].includes(key)
              ? "<random>"
              : key === "redirect_uri"
                ? value.replace(/:\d+\//, ":<port>/")
                : value
                    .replace(port(euOrigin), "<eu-origin>")
                    .replaceAll(origin, "<origin>"),
          ]),
        );
  return { ...request, body };
}

function normalizeConfig(text: string): unknown {
  return JSON.parse(text, (key, value: unknown) => {
    if (key === "expires_at" && typeof value === "number") {
      if (value > now() + hour - 120 && value <= now() + hour) {
        return "<in an hour>";
      }
      return Math.abs(value - now()) < 120 ? "<just now>" : value;
    }
    return typeof value === "string"
      ? value
          .replace(port(euOrigin), "<eu-origin>")
          .replaceAll(origin, "<origin>")
      : value;
  });
}

function flow(
  args: readonly string[],
  options: Parameters<typeof runFlow>[2] = {},
): Promise<FlowResult> {
  return runFlow(cliCommand, args, options);
}

const profiles = (
  login: Record<string, unknown> | undefined,
  extra: Record<string, unknown> = {},
) => ({
  active_environment: "sandbox",
  someKeyOnlyTheTsCliKnows: { kept: true },
  environments: {
    sandbox: {
      name: "sandbox",
      type: "Sandbox",
      endpoint: `${origin}/api/v2`,
      datedEndpoint: origin,
      ...(login ? { login } : {}),
      ...extra,
    },
    production: {
      name: "production",
      type: "Production",
      endpoint: "https://api.example.test/api/v2",
    },
  },
});

const signedIn = (access: string, extra: Record<string, unknown> = {}) => ({
  issuer: origin,
  resource: `${origin}/cli`,
  access_token: access,
  refresh_token: "refresh_ok",
  expires_at: now() + hour,
  scope: "openid profile email offline_access paid:cli",
  email: "user@example.test",
  ...extra,
});

describe.skipIf(!cliBuilt)("the CLI's sign-in and profiles", () => {
  beforeAll(startServer);
  afterAll(() => {
    server?.close();
    euServer?.close();
    rmSync(workDir, { recursive: true, force: true });
  });

  const legacy = () => ["--legacy-base-url", `${origin}/api/v2`];
  const approve = (code: string): Browser => ({
    callback: (authorize) => ({
      code,
      state: authorize.searchParams.get("state")!,
    }),
  });

  it.each([
    ["two organizations, none chosen", "code_many", [], {}],
    ["one organization", "code_one", [], {}],
    ["--org by name", "code_many", ["--org", "globex industries"], {}],
    ["--org that isn't theirs", "code_many", ["--org", "nope"], {}],
    ["no organization", "code_none", [], {}],
    ["a token exchange that fails", "code_bad", [], {}],
    [
      "the app's own landing page",
      "code_many",
      [],
      {
        cliConfig: {
          signedInUrl: "https://app.example.test/cli/signed-in?x=1",
        },
      },
    ],
    ["no CLI config published", "code_many", [], { cliConfig: "missing" }],
  ] as const)(
    "login in the browser: %s",
    async (_name, code, args, modeOverride) => {
      const result = await flow(["login", ...legacy(), ...args], {
        browser: approve(code),
        mode: modeOverride as Mode,
        config: {},
      });
      expect(result).toMatchSnapshot();
      expect(result.requests.length).toBeGreaterThan(2);
    },
  );

  it("login in the browser keeps the organization the profile had", async () => {
    const result = await flow(["login"], {
      browser: approve("code_many"),
      config: profiles(signedIn("tok_old", { organization_id: "org_b" })),
    });
    expect(result).toMatchSnapshot();
  });

  it("login in the browser, cancelled there", async () => {
    const result = await flow(["login", ...legacy()], {
      browser: { callback: () => ({ error: "access_denied" }) },
      config: {},
    });
    expect(result).toMatchSnapshot();
    expect(result.callback?.status).toBe(400);
  });

  it("login in the browser, back with the wrong state", async () => {
    const result = await flow(["login", ...legacy()], {
      browser: { callback: () => ({ code: "code_many", state: "forged" }) },
      mode: { cliConfig: { signedInUrl: "https://app.example.test/done" } },
      config: {},
    });
    expect(result).toMatchSnapshot();
  });

  it("login with PAID_OAUTH_RESOURCE", async () => {
    const result = await flow(["login", ...legacy()], {
      browser: approve("code_one"),
      env: { PAID_OAUTH_RESOURCE: "https://other.example.test/cli" },
      config: {},
    });
    expect(result).toMatchSnapshot();
  });

  it.each([
    ["approved after waiting", {}],
    ["no device sign-in offered", { noDevice: true }],
    ["no sign-in offered at all", { noOAuth: true }],
  ] as const)("login --device: %s", async (_name, modeOverride) => {
    const result = await flow(["login", "--device", ...legacy()], {
      mode: modeOverride,
      config: {},
    });
    expect(result).toMatchSnapshot();
  });

  it.each([
    ["two organizations", "tok_many", {}],
    ["one chosen", "tok_many", { organization_id: "org_b" }],
    [
      "a live organization and its sandbox",
      "tok_sandbox",
      { organization_id: "org_test" },
    ],
    ["none", "tok_none", {}],
    ["a revoked sign-in", "tok_expired", {}],
  ] as const)("login list: %s", async (_name, access, extra) => {
    const result = await flow(["login", "list"], {
      config: profiles(signedIn(access, extra)),
    });
    expect(result).toMatchSnapshot();
  });

  it.each([
    ["by name", ["switch", "globex industries"], "tok_many"],
    ["by id", ["switch", "org_a"], "tok_many"],
    ["to one they aren't in", ["switch", "Initech"], "tok_many"],
    ["to a name two share", ["switch", "ACME"], "tok_dupe"],
    ["to a name a sandbox shares", ["switch", "paid"], "tok_sandbox"],
    [
      "to the sandbox by its label",
      ["switch", "Paid (sandbox)"],
      "tok_sandbox",
    ],
    ["to a sandbox by id", ["switch", "org_x"], "tok_sandbox"],
    ["without a name, not at a terminal", ["switch"], "tok_many"],
    ["when not signed in", ["switch", "org_a"], undefined],
  ] as const)("switch %s", async (_name, args, access) => {
    const result = await flow(args, {
      config: profiles(access ? signedIn(access) : undefined),
    });
    expect(result).toMatchSnapshot();
  });

  it.each([
    [
      "an API key",
      () => profiles(undefined, { api_key: "paid_sk_test_abcdef123456" }),
      {},
    ],
    [
      "an API key and a sign-in",
      () => profiles(signedIn("tok_many"), { api_key: "short" }),
      {},
    ],
    [
      "a sign-in with an organization",
      () => profiles(signedIn("tok_many", { organization_id: "org_b" })),
      {},
    ],
    ["a sign-in without one", () => profiles(signedIn("tok_many")), {}],
    ["PAID_ORG", () => profiles(signedIn("tok_many")), { PAID_ORG: "org_a" }],
    [
      "a sandbox in use",
      () => profiles(signedIn("tok_sandbox", { organization_id: "org_test" })),
      {},
    ],
    ["nothing", () => profiles(undefined), {}],
    [
      "a sign-in saved without its issuer",
      () => profiles(signedIn("tok_many", { issuer: undefined })),
      {},
    ],
    ["a revoked sign-in", () => profiles(signedIn("tok_expired")), {}],
  ] as const)("whoami with %s", async (_name, config, env) => {
    const result = await flow(["whoami"], { config: config(), env });
    expect(result).toMatchSnapshot();
  });

  it.each([
    ["signed in", () => profiles(signedIn("tok_many")), {}],
    [
      "a token already revoked",
      () =>
        profiles(signedIn("tok_many", { refresh_token: "refresh_revoked" })),
      {},
    ],
    [
      "no revocation endpoint",
      () => profiles(signedIn("tok_many")),
      { noRevocation: true },
    ],
    ["not signed in", () => profiles(undefined), {}],
  ] as const)("logout: %s", async (_name, config, modeOverride) => {
    const result = await flow(["logout"], {
      config: config(),
      mode: modeOverride,
    });
    expect(result).toMatchSnapshot();
  });

  it.each([
    ["switches", ["profile", "switch", "production"]],
    ["an unknown profile", ["profile", "switch", "nope"]],
  ])("profile switch: %s", async (_name, args) => {
    const result = await flow(args, { config: profiles(undefined) });
    expect(result).toMatchSnapshot();
  });

  it.each([
    [
      "login -i with --api-key",
      [
        "login",
        "-i",
        "--api-key",
        "paid_sk_new_key_123456",
        "--env-type",
        "Production",
        "--skip-agent-skill",
        "--skip-setup-prompt",
      ],
    ],
    [
      "login with --api-key alone",
      [
        "--api-key",
        "paid_sk_new_key_123456",
        "login",
        "--skip-agent-skill",
        "--skip-setup-prompt",
        "--env",
        "staging",
      ],
    ],
    [
      "the hidden init",
      [
        "init",
        "--api-key",
        "paid_sk_new_key_123456",
        "--skip-agent-skill",
        "--skip-setup-prompt",
        "--base-url",
        "https://v1.example.test",
      ],
    ],
  ])("%s", async (_name, args) => {
    const result = await flow(args, {
      config: profiles(signedIn("tok_many")),
    });
    expect(result).toMatchSnapshot();
  });

  it("login -i with the key typed in", async () => {
    const result = await flow(
      ["login", "-i", "--skip-agent-skill", "--skip-setup-prompt"],
      {
        config: {},
        stdin: "paid_sk_typed_123456\n",
      },
    );
    expect(result).toMatchSnapshot();
  });

  const legacyGet = ["legacy", "customer", "get", "cus_1"];

  it.each([
    ["renews an expiring sign-in", { expires_at: now() - 10 }],
    [
      "with a refresh token that's no good",
      { expires_at: now() - 10, refresh_token: "refresh_bad" },
    ],
    [
      "with no refresh token",
      { expires_at: now() - 10, refresh_token: undefined },
    ],
    ["a sign-in that isn't expiring", {}],
  ])("a request %s", async (_name, extra) => {
    const login = signedIn("tok_old", { organization_id: "org_a", ...extra });
    const result = await flow(legacyGet, { config: profiles(login) });
    expect(result).toMatchSnapshot();
    expect(result.lockLeft).toBe(false);
  });

  it("takes over a lock a crashed command left", async () => {
    for (const command of [cliCommand]) {
      const file = path.join(workDir, `stale-${++runCount}.json`);
      writeFileSync(file, JSON.stringify(profiles(undefined)));
      writeFileSync(`${file}.lock`, "someone-else");
      const old = new Date(Date.now() - 60_000);
      utimesSync(`${file}.lock`, old, old);
      const result = await runFlow(
        command,
        ["profile", "switch", "production"],
        { configFile: file },
      );
      expect(result.exit, command).toBe(0);
      expect(result.lockLeft, command).toBe(false);
    }
  });

  it("waits for a lock another command holds", async () => {
    for (const command of [cliCommand]) {
      const file = path.join(workDir, `held-${++runCount}.json`);
      writeFileSync(file, JSON.stringify(profiles(undefined)));
      writeFileSync(`${file}.lock`, "someone-else");
      const started = Date.now();
      setTimeout(() => rmSync(`${file}.lock`), 1500);
      const result = await runFlow(
        command,
        ["profile", "switch", "production"],
        { configFile: file },
      );
      expect(result.exit, command).toBe(0);
      expect(Date.now() - started, command).toBeGreaterThanOrEqual(1400);
      expect(
        JSON.parse(readFileSync(file, "utf8")).active_environment,
        command,
      ).toBe("production");
    }
  });

  it("renews once when two commands need it at the same moment", async () => {
    for (let round = 0; round < 3; round++) {
      const file = path.join(workDir, `race-${++runCount}.json`);
      writeFileSync(
        file,
        JSON.stringify(
          profiles(
            signedIn("tok_old", {
              expires_at: now() - 10,
              organization_id: "org_a",
            }),
          ),
        ),
      );
      mode = {};
      recorded = [];
      usedRefreshTokens = new Set();
      const [first, second] = await Promise.all([
        runFlow(cliCommand, legacyGet, { configFile: file, keepState: true }),
        runFlow(cliCommand, legacyGet, { configFile: file, keepState: true }),
      ]);
      expect(first.exit, first.stderr).toBe(0);
      expect(second.exit, second.stderr).toBe(0);
      const refreshes = recorded.filter(
        (request) =>
          typeof request.body === "object" &&
          request.body.grant_type === "refresh_token",
      );
      expect(refreshes).toHaveLength(1);
      expect(JSON.parse(first.stdout).token).toBe("tok_many");
      expect(JSON.parse(second.stdout).token).toBe("tok_many");
      const saved = JSON.parse(readFileSync(file, "utf8"));
      expect(saved.environments.sandbox.login.refresh_token).toBe("refresh_2");
      expect(existsSync(`${file}.lock`)).toBe(false);
    }
  });

  describe("two regions", () => {
    const regions = () => ({
      PAID_CLI_REGIONS: JSON.stringify({
        us: {
          legacyBaseUrl: `${origin}/api/v2`,
          baseUrl: origin,
          dashboardUrl: "https://app.example.test",
        },
        eu: {
          legacyBaseUrl: `${euOrigin}/api/v2`,
          baseUrl: euOrigin,
          dashboardUrl: "https://app.eu.example.test",
        },
      }),
    });
    const inEu = (access: string, extra: Record<string, unknown> = {}) =>
      signedIn(access, {
        issuer: euOrigin,
        resource: `${euOrigin}/cli`,
        ...extra,
      });
    const profile = (fields: Record<string, unknown>) => ({
      active_environment: "sandbox",
      environments: {
        sandbox: { name: "sandbox", type: "Sandbox", ...fields },
      },
    });
    const both = () =>
      profile({
        login: inEu("tok_eu", { organization_id: "org_eu" }),
        logins: { us: signedIn("tok_many", { organization_id: "org_a" }) },
      });
    const inOrder = (result: FlowResult) => ({
      ...result,
      requests: [...result.requests].sort((a, b) =>
        JSON.stringify(a).localeCompare(JSON.stringify(b)),
      ),
    });
    const sandbox = (result: FlowResult) =>
      (result.config as { environments: { sandbox: Record<string, any> } })
        .environments.sandbox;

    it("signs in to the EU and stays signed in to the US", async () => {
      const result = await flow(["login", "--region", "eu"], {
        config: profile({ login: signedIn("tok_many") }),
        env: regions(),
        browser: approve("code_eu"),
      });
      expect(result).toMatchSnapshot();
      expect(new Set(regionsHit)).toEqual(new Set(["eu"]));
      expect(sandbox(result).login.access_token).toBe("tok_eu");
      expect(sandbox(result).logins.us.access_token).toBe("tok_many");
    });

    it("lists both regions' organizations, tagged", async () => {
      const result = await flow(["login", "list"], {
        config: both(),
        env: regions(),
      });
      expect(inOrder(result)).toMatchSnapshot();
      expect(new Set(regionsHit)).toEqual(new Set(["us", "eu"]));
    });

    it("lists one region's with --region", async () => {
      const result = await flow(["--region", "us", "login", "list"], {
        config: both(),
        env: regions(),
      });
      expect(result.stdout).not.toContain("org_eu");
      expect(regionsHit).toEqual(["us"]);
    });

    it("switches to a US organization, and requests go to the US", async () => {
      const file = path.join(workDir, `regions-${++runCount}.json`);
      writeFileSync(file, JSON.stringify(both()));
      const switched = await runFlow(
        cliCommand,
        ["switch", "Globex Industries"],
        { configFile: file, env: regions() },
      );
      expect(inOrder(switched)).toMatchSnapshot();
      expect(sandbox(switched).login.access_token).toBe("tok_many");
      expect(sandbox(switched).logins.eu.organization_id).toBe("org_eu");

      const request = await runFlow(cliCommand, legacyGet, {
        configFile: file,
        env: regions(),
      });
      expect(regionsHit).toEqual(["us"]);
      expect(JSON.parse(request.stdout)).toMatchObject({
        token: "tok_many",
        organization: "org_b",
      });
    });

    it.each([
      ["--region", ["--region", "us"], {}],
      ["PAID_REGION", [], { PAID_REGION: "US" }],
    ])("%s sends one command to that region", async (_name, args, env) => {
      const result = await flow([...args, ...legacyGet], {
        config: both(),
        env: { ...regions(), ...env },
      });
      expect(regionsHit).toEqual(["us"]);
      expect(JSON.parse(result.stdout)).toMatchObject({
        token: "tok_many",
        organization: "org_a",
      });
    });

    it("says how to sign in to a region it isn't signed in to", async () => {
      const result = await flow(["--region", "eu", ...legacyGet], {
        config: profile({ login: signedIn("tok_many") }),
        env: regions(),
      });
      expect(result.exit).toBe(1);
      expect(result.stderr).toContain(
        "Not signed in to Paid EU. Run 'paid login --region eu'.",
      );
      expect(regionsHit).toEqual([]);
    });

    it("refuses a region it doesn't know", async () => {
      const result = await flow(["--region", "asia", "whoami"], {
        config: both(),
      });
      expect(result.exit).toBe(1);
      expect(result.stderr).toContain('Unknown region "asia". Use us or eu.');
    });

    it("whoami says the region and its URLs", async () => {
      const result = await flow(["whoami"], { config: both(), env: regions() });
      expect(result).toMatchSnapshot();
    });

    it("logout --region signs out of that region only", async () => {
      const result = await flow(["logout", "--region", "eu"], {
        config: both(),
        env: regions(),
      });
      expect(result).toMatchSnapshot();
      expect(new Set(regionsHit)).toEqual(new Set(["eu"]));
      expect(sandbox(result).login.access_token).toBe("tok_many");
      expect(sandbox(result).logins).toBeUndefined();
    });

    it("logout signs out of every region", async () => {
      const result = await flow(["logout"], { config: both(), env: regions() });
      expect(result.stdout).toContain("of EU");
      expect(result.stdout).toContain("of US");
      expect(sandbox(result).login).toBeUndefined();
      expect(sandbox(result).logins).toBeUndefined();
    });

    it("an EU API key beside a US sign-in goes to the EU", async () => {
      const result = await flow(legacyGet, {
        config: profile({
          login: signedIn("tok_many", { organization_id: "org_a" }),
          api_key: "paid_sk_eu_key_123456",
          region: "eu",
        }),
        env: regions(),
      });
      expect(regionsHit).toEqual(["eu"]);
      expect(JSON.parse(result.stdout).token).toBe("paid_sk_eu_key_123456");
    });

    it("a region whose sign-in can't renew leaves the other usable", async () => {
      const file = path.join(workDir, `regions-${++runCount}.json`);
      writeFileSync(
        file,
        JSON.stringify(
          profile({
            login: inEu("tok_eu", {
              organization_id: "org_eu",
              expires_at: now() - 10,
              refresh_token: "refresh_bad",
            }),
            logins: { us: signedIn("tok_many", { organization_id: "org_a" }) },
          }),
        ),
      );
      const listed = await runFlow(cliCommand, ["login", "list"], {
        configFile: file,
        env: regions(),
      });
      expect(listed.exit, listed.stderr).toBe(0);
      expect(listed.stdout).toContain("Couldn't load your EU organizations");
      expect(listed.stdout).toContain("Globex Industries");

      const switched = await runFlow(
        cliCommand,
        ["switch", "Globex Industries"],
        { configFile: file, env: regions() },
      );
      expect(switched.exit, switched.stderr).toBe(0);
      expect(sandbox(switched).login.access_token).toBe("tok_many");
      expect(sandbox(switched).login.organization_id).toBe("org_b");
    });

    it("an API key saved for the EU goes to the EU", async () => {
      const file = path.join(workDir, `regions-${++runCount}.json`);
      const saved = await runFlow(
        cliCommand,
        [
          "login",
          "-i",
          "--region",
          "eu",
          "--skip-agent-skill",
          "--skip-setup-prompt",
        ],
        { configFile: file, env: regions(), stdin: "paid_sk_eu_key_123456\n" },
      );
      expect(saved.exit, saved.stderr).toBe(0);
      expect(saved.stdout).toContain("app.eu.example.test");
      expect(sandbox(saved).region).toBe("eu");
      const request = await runFlow(cliCommand, legacyGet, {
        configFile: file,
        env: regions(),
      });
      expect(regionsHit).toEqual(["eu"]);
      expect(JSON.parse(request.stdout).token).toBe("paid_sk_eu_key_123456");
    });
  });
});
