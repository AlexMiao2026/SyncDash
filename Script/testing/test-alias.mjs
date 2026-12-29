// Source: 0_devControl/test_support/test-alias.mjs. Keep selectors in the owning package.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { constants } from "node:os";
import { Run } from "./run-history.mjs";

const previews = new Set(["--help", "-h", "--version", "-V", "--plan", "--preview", "--dry-run", "--list", "--no-run"]);

async function execute(program, args, termination = {}) {
  const child = spawn(program, args, { stdio: "inherit" });
  const interrupt = () => child.kill("SIGINT");
  const terminate = () => child.kill("SIGTERM");
  process.on("SIGINT", interrupt);
  process.on("SIGTERM", terminate);
  try {
    const [code, signal] = await once(child, "exit");
    if (!signal) return code;
    termination.signal = constants.signals[signal];
    return 128 + termination.signal;
  } catch (error) {
    console.error(error.message);
    return error.code === "ENOENT" ? 127 : 126;
  } finally {
    process.off("SIGINT", interrupt);
    process.off("SIGTERM", terminate);
  }
}

function preview(commands, extra) {
  const [, program, ...args] = commands[0];
  const vitest = args[0]?.endsWith("/vitest.mjs");
  if (!extra.some(arg => previews.has(arg) || (vitest && arg === "-v"))) return;
  // A chain's earlier steps would still execute. Only delegate safe leaf requests.
  if (commands.length === 1 && !extra.some(arg => ["--plan", "--preview", "--dry-run"].includes(arg))) {
    const [flag, ...filters] = extra;
    if (vitest && flag === "--list") return execute(program, [args[0], "list", ...filters]);
    if (flag === "--version" || flag === "-V" || (vitest && flag === "-v")) {
      // Vitest handles --version only without the run subcommand.
      return execute(program, vitest ? [args[0], "--version"] : ["--version"]);
    }
    if (flag === "--help" || flag === "-h") {
      if (vitest) return execute(program, [...args, flag, ...filters.filter(arg => arg === "--expand-help")]);
      return execute(program, program === "cargo" ? [...args, flag] : [flag]);
    }
  }
  for (const [name] of commands) console.log(name);
  return 0;
}

export async function runAlias(root, project, alias, commands, { partialExitCode } = {}) {
  const extra = process.argv.slice(2);
  const separator = extra.indexOf("--");
  // Cargo builds the test binary before libtest can list its cases.
  const cargo = commands.length === 1 && commands[0][1] === "cargo";
  const options = cargo ? extra.filter((arg, index) => {
    if (separator < 0 || index < separator) return arg !== "--no-run";
    return arg !== "--list";
  }) : extra;
  const compile = options.length !== extra.length;
  const plan = preview(commands, options);
  if (plan !== undefined) return plan;
  const steps = [];
  const run = new Run(root, project, {
    stage: alias, kind: compile ? "build" : "test", preferredMode: "standard", executionMode: "direct",
  });
  console.error("Run " + run.runId);
  try {
    for (const [name, program, ...args] of commands) {
      const step = { name, status: "running" };
      steps.push(step);
      run.update({ steps });
      const start = performance.now();
      if (steps.length === commands.length) args.push(...extra);
      const termination = {};
      const code = await execute(program, args, termination);
      step.durationMs = Math.floor(performance.now() - start);
      step.status = code === 0 ? "passed" : [130, 143].includes(code) ? "cancelled" : "failed";
      if (code !== 0 && !termination.signal && code === partialExitCode) step.status = "partial";
      if (code !== 0) {
        run.finish(step.status, { steps, ...termination, exitCode: termination.signal ? -termination.signal : code });
        return code;
      }
    }
  } catch (error) {
    steps.at(-1).status = "failed";
    run.finish("failed", { steps });
    throw error;
  }
  run.finish("passed", { steps, exitCode: 0 });
  return 0;
}
