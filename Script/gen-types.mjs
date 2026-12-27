#!/usr/bin/env node
// Generate Rust-owned TypeScript contracts, then sanitize ts-rs JSDoc and whitespace.
// Never edit Dev/typescript/core/types/generated/ by hand.

import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { Run } from "./testing/run-history.mjs";
import { scratch as createScratch, removeScratch } from "./testing/scratch.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const genDir = join(repoRoot, "Dev", "typescript", "core", "types", "generated");
const args = process.argv.slice(2);
const checkOnly = args.includes("--check");
const previews = ["--help", "-h", "--version", "-v", "-V", "--dry-run", "--preview", "--plan", "--list", "--no-run"];
if (args.some(arg => previews.includes(arg))) {
  console.log("Usage: node Script/gen-types.mjs [--check]");
  console.log(checkOnly ? "Check generated bindings against Rust exports." : "Generate TypeScript bindings from Rust.");
  process.exit(0);
}
if (args.some(arg => arg !== "--check")) throw new Error("Expected only the optional --check flag");

function run(args, scratch) {
  execFileSync("cargo", args, {
    cwd: repoRoot,
    stdio: "inherit",
    env: { ...process.env, TS_RS_EXPORT_DIR: join(scratch ?? repoRoot, "bindings") },
  });
}

// Escape star-slash sequences inside a doc block; the real terminator line (those two characters alone) is left as is.
// This function's own comment is deliberately a line comment — as a block comment it would hit the very bug it fixes.
function sanitize(text) {
  const out = [];
  let inDoc = false;
  for (const line of text.replace(/\r\n?/g, "\n").split("\n")) {
    const t = line.trim();
    if (!inDoc && t.startsWith("/**")) {
      inDoc = !t.endsWith("*/") || t === "/**";
      out.push(inDoc ? line : line.replace(/(?!^)\*\//g, "*\\/"));
      continue;
    }
    if (inDoc) {
      if (t === "*/") {
        inDoc = false;
        out.push(line);
        continue;
      }
      out.push(line.replaceAll("*/", "*\\/"));
      continue;
    }
    out.push(line);
  }
  return out.join("\n").replace(/[ \t]+$/gm, "");
}

function typeFiles(directory) {
  return readdirSync(directory).filter((name) => name.endsWith(".ts")).sort();
}

function exportBindings(scratch) {
  const outputDir = scratch
    ? join(scratch, "Dev", "typescript", "core", "types", "generated")
    : genDir;
  console.log("[1/2] exporting Rust wire types …");
  run(["test", "--workspace", "--quiet", "--lib", "--bins", "--features", "export-types", "export_bindings"], scratch);

  console.log("[2/2] sanitizing generated output …");
  let touched = 0;
  for (const name of typeFiles(outputDir)) {
    const path = join(outputDir, name);
    const before = readFileSync(path, "utf8");
    const after = sanitize(before);
    if (after !== before) {
      writeFileSync(path, after);
      touched++;
      console.log(`      fixed ${name}`);
    }
  }

  const files = typeFiles(outputDir);
  if (checkOnly) {
    const committed = typeFiles(genDir);
    const stale = files.filter((name) => (
      !committed.includes(name)
      || readFileSync(join(outputDir, name), "utf8") !== readFileSync(join(genDir, name), "utf8")
    ));
    const removed = committed.filter((name) => !files.includes(name));
    if (stale.length > 0 || removed.length > 0) {
      throw new Error(`generated TypeScript bindings are stale: ${[...stale, ...removed].join(", ")}`);
    }
    console.log(`done: ${files.length} generated types are current.`);
  } else {
    console.log(`done: ${files.length} types, ${touched} needed sanitizing.`);
  }
}

// Selected tests and full suites already own their history record.
const parent = /^[A-Za-z0-9_-]{1,96}$/.test(process.env.RUN_HISTORY_PARENT_ID ?? "");
const history = parent ? undefined : new Run(repoRoot, "syncdash", {
  kind: checkOnly ? "test" : "build", stage: checkOnly ? "gen:types:check" : "gen:types",
});
if (history) console.log("Bindings run", history.runId);
try {
  const scratch = checkOnly ? createScratch("SyncDash", "syncdash-types-") : null;
  try {
    exportBindings(scratch);
  } finally {
    if (scratch) removeScratch(scratch);
  }
} catch (error) {
  history?.finish("failed", { exitCode: 1 });
  throw error;
}
history?.finish("passed", { exitCode: 0 });
