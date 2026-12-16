import { execFile, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";

import { cli, cliBuilt } from "./harness.js";

const newVersion = "99.0.0";
const platform = `${process.platform}-${process.arch}`;
const asset = `paid-${platform}.tar.gz`;
const released = `#!/bin/sh\necho ${newVersion}\n`;

let server: Server;
let origin = "";
let home = "";
let latest = newVersion;
let checksum = "";
let archive: Buffer;
let checks = 0;

interface RunResult {
  readonly exit: number;
  readonly stdout: string;
  readonly stderr: string;
}

function environment(extra: Record<string, string> = {}) {
  return {
    PATH: process.env.PATH ?? "",
    HOME: home,
    NO_COLOR: "1",
    PAID_CONFIG: path.join(home, "none.json"),
    PAID_CLI_REGISTRY: origin,
    PAID_DOWNLOAD_BASE: origin,
    ...extra,
  };
}

function run(
  file: string,
  args: readonly string[],
  extra: Record<string, string> = {},
): Promise<RunResult> {
  return new Promise((resolve) => {
    execFile(
      file,
      args,
      { env: environment(extra), timeout: 20_000 },
      (error, stdout, stderr) =>
        resolve({
          exit: error ? Number(error.code ?? 1) : 0,
          stdout,
          stderr,
        }),
    );
  });
}

function runAtTerminal(file: string, args: readonly string[], extra = {}) {
  const command = [file, ...args].join(" ");
  const script =
    process.platform === "darwin"
      ? `script -q /dev/null ${command}`
      : `script -qec "${command}" /dev/null`;
  return run("sh", ["-c", `${script} </dev/null`], extra);
}

function installAt(directory: string): string {
  mkdirSync(directory, { recursive: true });
  const target = path.join(directory, "paid");
  copyFileSync(cli[0]!, target);
  chmodSync(target, 0o755);
  return target;
}

const statePath = () => path.join(home, ".paid/update-check.json");

function saveState(state: object) {
  mkdirSync(path.dirname(statePath()), { recursive: true });
  writeFileSync(statePath(), JSON.stringify(state));
}

const seconds = () => Math.floor(Date.now() / 1000);

describe.skipIf(!cliBuilt || process.platform === "win32")(
  "paid update",
  () => {
    beforeAll(async () => {
      const work = mkdtempSync(path.join(os.tmpdir(), "paid-release-"));
      writeFileSync(path.join(work, "paid"), released, { mode: 0o755 });
      execFileSync("tar", ["-czf", path.join(work, asset), "-C", work, "paid"]);
      archive = readFileSync(path.join(work, asset));
      rmSync(work, { recursive: true });
      server = createServer((request, response) => {
        const url = request.url ?? "";
        if (url.endsWith("/dist-tags")) {
          checks += 1;
          response.end(JSON.stringify({ latest, next: "100.0.0" }));
        } else if (url.endsWith(asset)) response.end(archive);
        else if (url.endsWith("SHA256SUMS"))
          response.end(`${checksum}  ${asset}\n`);
        else response.writeHead(404).end();
      });
      await new Promise<void>((resolve) =>
        server.listen(0, "127.0.0.1", resolve),
      );
      origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    });
    afterAll(() => {
      server.close();
    });
    beforeEach(() => {
      home = realpathSync(mkdtempSync(path.join(os.tmpdir(), "paid-update-")));
      latest = newVersion;
      checksum = createHash("sha256").update(archive).digest("hex");
      checks = 0;
    });

    it("replaces a standalone install in its own folder", async () => {
      const paid = installAt(path.join(home, "tools"));
      const result = await run(paid, ["update"]);
      expect(result.stderr).toBe("");
      expect(result.stdout).toMatch(/^Updated paid from \S+ to 99\.0\.0\.\n$/);
      expect(readFileSync(paid, "utf8")).toBe(released);
      expect(existsSync(path.join(home, ".zshrc"))).toBe(false);
    });

    it("keeps the installed copy when the download fails its checksum", async () => {
      const paid = installAt(path.join(home, "tools"));
      const before = readFileSync(paid);
      checksum = "0".repeat(64);
      const result = await run(paid, ["update"]);
      expect(result.exit).toBe(1);
      expect(result.stderr).toContain("Nothing was installed");
      expect(readFileSync(paid).equals(before)).toBe(true);
    });

    it("only says so with --check", async () => {
      const paid = installAt(path.join(home, "tools"));
      const before = readFileSync(paid);
      const result = await run(paid, ["update", "--check"]);
      expect(result.exit).toBe(0);
      expect(result.stdout).toContain("paid 99.0.0 is available");
      expect(readFileSync(paid).equals(before)).toBe(true);
    });

    it("does nothing when it's up to date", async () => {
      latest = "0.0.1";
      const paid = installAt(path.join(home, "tools"));
      const result = await run(paid, ["update"]);
      expect(result.exit).toBe(0);
      expect(result.stdout).toMatch(/is up to date\.\n$/);
    });

    it("updates a global npm install with npm, in the same prefix", async () => {
      const paid = installAt(
        path.join(home, "prefix/lib/node_modules/@paid-ai/cli/bin"),
      );
      const stub = path.join(home, "stub");
      mkdirSync(stub);
      writeFileSync(
        path.join(stub, "npm"),
        `#!/bin/sh\necho "npm $*"\nrm "${paid}"\nprintf '#!/bin/sh\\necho ${newVersion}\\n' > "${paid}"\nchmod +x "${paid}"\n`,
        { mode: 0o755 },
      );
      const result = await run(paid, ["update"], {
        PATH: `${stub}:${process.env.PATH}`,
      });
      expect(result.stdout).toContain(
        `npm install -g --prefix ${home}/prefix @paid-ai/cli@99.0.0`,
      );
      expect(result.stdout).toContain("to 99.0.0.");
    });

    it("names the command for a project's own copy", async () => {
      const paid = installAt(
        path.join(home, "app/node_modules/@paid-ai/cli/bin"),
      );
      const result = await run(paid, ["update"]);
      expect(result.exit).toBe(0);
      expect(result.stdout).toContain("npm install @paid-ai/cli@latest");
    });

    it("leaves a development build alone", async () => {
      const paid = installAt(path.join(home, "target/release"));
      const result = await run(paid, ["update"]);
      expect(result.exit).toBe(1);
      expect(result.stderr).toContain("development build");
    });

    it("checks in the background, then says so once a day at a terminal", async () => {
      const paid = installAt(path.join(home, "tools"));
      const first = await runAtTerminal(paid, ["profile"], { CI: "" });
      expect(first.stdout).not.toContain("is available");
      await expect
        .poll(
          () => existsSync(statePath()) && readFileSync(statePath(), "utf8"),
        )
        .toContain(newVersion);
      const second = await runAtTerminal(paid, ["profile"], { CI: "" });
      expect(second.stdout).toContain("paid 99.0.0 is available");
      const third = await runAtTerminal(paid, ["profile"], { CI: "" });
      expect(third.stdout).not.toContain("is available");
      expect(checks).toBe(1);
    });

    it("stays quiet in scripts, in CI, with --json and when turned off", async () => {
      const paid = installAt(path.join(home, "tools"));
      saveState({ checkedAt: seconds(), notifiedAt: 0, latest: newVersion });
      const piped = path.join(home, "piped.sh");
      writeFileSync(piped, `#!/bin/sh\n${paid} profile | cat\n`, {
        mode: 0o755,
      });
      const quiet = [
        await runAtTerminal(piped, [], { CI: "" }),
        await run(paid, ["profile"], { CI: "" }),
        await runAtTerminal(paid, ["profile"], { CI: "true" }),
        await runAtTerminal(paid, ["--json", "profile"], { CI: "" }),
        await runAtTerminal(paid, ["profile"], {
          CI: "",
          PAID_NO_UPDATE_CHECK: "1",
        }),
      ];
      for (const result of quiet) {
        expect(result.stdout).toContain("No active Paid environment profile");
        expect(result.stdout + result.stderr).not.toContain("is available");
      }
      const loud = await runAtTerminal(paid, ["profile"], { CI: "" });
      expect(loud.stdout).toContain("paid 99.0.0 is available");
    });
  },
);
