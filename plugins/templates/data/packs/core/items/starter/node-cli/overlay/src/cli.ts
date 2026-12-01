#!/usr/bin/env node
import { parseArgs } from "node:util";

const usage = `{{title}}

Usage: {{name}} [options] <name>

Options:
  -l, --loud   Print the greeting in capitals
  -h, --help   Show this help`;

function main(argv: string[]): number {
  const { values, positionals } = parseArgs({
    args: argv,
    allowPositionals: true,
    options: {
      loud: { type: "boolean", short: "l" },
      help: { type: "boolean", short: "h" },
    },
  });

  if (values.help) {
    console.log(usage);
    return 0;
  }

  const [name] = positionals;
  if (!name) {
    console.error(usage);
    return 1;
  }

  const greeting = `Hello, ${name}!`;
  console.log(values.loud ? greeting.toUpperCase() : greeting);
  return 0;
}

try {
  process.exitCode = main(process.argv.slice(2));
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
}
