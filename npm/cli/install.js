"use strict";
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");
const { binaryPath } = require("./platform.js");

function main() {
  if (process.platform === "win32") return;

  const binary = binaryPath();
  const target = path.join(__dirname, "bin", "paid");
  const { version } = require("./package.json");
  const staged = `${target}.${process.pid}.tmp`;
  fs.copyFileSync(binary, staged);
  fs.chmodSync(staged, 0o755);
  const reported = execFileSync(staged, ["--version"], {
    encoding: "utf8",
  }).trim();
  if (reported !== version) {
    fs.rmSync(staged, { force: true });
    throw new Error(`${binary} says it's ${reported}, not ${version}`);
  }
  fs.renameSync(staged, target);
}

try {
  main();
} catch (error) {
  console.warn(`@paid-ai/cli: using the Node launcher (${error.message})`);
}
