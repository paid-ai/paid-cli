"use strict";
const path = require("node:path");
const platforms = require("./platforms.json");

function platformPackage() {
  const key = `${process.platform}-${process.arch}`;
  const platform = platforms.find((item) => item.key === key);
  if (!platform) {
    throw new Error(
      `The Paid CLI has no build for ${key}. It runs on ${platforms.map((item) => item.key).join(", ")}.`,
    );
  }
  return { name: `@paid-ai/cli-${platform.key}`, binary: platform.binary };
}

function binaryPath() {
  const { name, binary } = platformPackage();
  let directory;
  try {
    directory = path.dirname(require.resolve(`${name}/package.json`));
  } catch {
    throw new Error(
      `The Paid CLI's ${name} package isn't installed. Reinstall without --omit=optional (npm install @paid-ai/cli).`,
    );
  }
  return path.join(directory, "bin", binary);
}

module.exports = { binaryPath };
