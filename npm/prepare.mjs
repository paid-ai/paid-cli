#!/usr/bin/env node
import {
  chmodSync,
  copyFileSync,
  cpSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const here = path.dirname(fileURLToPath(import.meta.url));
const { values } = parseArgs({
  options: {
    version: { type: "string" },
    artifacts: { type: "string" },
    out: { type: "string" },
    only: { type: "string" },
  },
});
const { version, artifacts, out, only } = values;
if (!version || !artifacts || !out) {
  console.error(
    "Usage: node prepare.mjs --version <semver> --artifacts <dir> --out <dir> [--only <target>]",
  );
  process.exit(1);
}
if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$/.test(version)) {
  console.error(`Not a semver version: ${version}`);
  process.exit(1);
}

const platforms = JSON.parse(
  readFileSync(path.join(here, "cli/platforms.json"), "utf8"),
);
const repository = {
  type: "git",
  url: "git+https://github.com/paid-ai/paid-cli.git",
};
const license = "MIT";
const description =
  "The monetization platform for AI agents. Design pricing, track costs, and show value.";

rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

for (const platform of platforms) {
  if (only && platform.target !== only) continue;
  const directory = path.join(out, `cli-${platform.key}`);
  mkdirSync(path.join(directory, "bin"), { recursive: true });
  const binary = path.join(directory, "bin", platform.binary);
  copyFileSync(path.join(artifacts, platform.target, platform.binary), binary);
  chmodSync(binary, 0o755);
  copyFileSync(
    path.join(here, "..", "LICENSE"),
    path.join(directory, "LICENSE"),
  );
  writeJson(path.join(directory, "package.json"), {
    name: `@paid-ai/cli-${platform.key}`,
    version,
    description: `The Paid CLI for ${platform.key}. Install @paid-ai/cli, which picks this for you.`,
    repository,
    license,
    os: [platform.os],
    cpu: [platform.cpu],
    files: ["bin", "LICENSE"],
    publishConfig: { access: "public" },
  });
}

const launcher = path.join(out, "cli");
cpSync(path.join(here, "cli"), launcher, { recursive: true });
chmodSync(path.join(launcher, "bin", "paid"), 0o755);
writeJson(path.join(launcher, "package.json"), {
  name: "@paid-ai/cli",
  version,
  description,
  repository,
  license,
  bin: { paid: "bin/paid" },
  files: [
    "bin",
    "install.js",
    "platform.js",
    "platforms.json",
    "README.md",
    "LICENSE",
  ],
  scripts: { postinstall: "node install.js" },
  optionalDependencies: Object.fromEntries(
    platforms.map((platform) => [`@paid-ai/cli-${platform.key}`, version]),
  ),
  engines: { node: ">=18" },
  publishConfig: { access: "public" },
});
for (const file of ["README.md", "LICENSE"]) {
  copyFileSync(path.join(here, "..", file), path.join(launcher, file));
}

function writeJson(file, value) {
  writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
}
