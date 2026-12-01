# {{name}}

{{title}}: a command-line tool written in TypeScript for Node.js. Arguments are read with Node's
own `parseArgs`; the build in `dist/` is what the `{{name}}` command runs, and the package can be
installed on this computer or published to npm.

## Where things go

- `src/cli.ts`: the entry point: usage text, argument parsing and the exit code. It keeps its first line `#!/usr/bin/env node`.
- `src/commands/<name>.ts`: the work of one subcommand, once the tool has several.
- `src/lib/`: logic the commands share.
- `package.json`: `bin` names the command; dependencies are added with `npm install <package>@<version>`.

## Commands

- `npm run dev -- <arguments>`: run the tool from source (`npm run dev -- --help`).
- `npm run build`: compile into `dist/`; `npm run typecheck`: the type check alone.
- `npm link`: install the built tool as the `{{name}}` command on this computer.

## Rules

1. Results go to stdout, messages and errors to stderr; failures set a non-zero `process.exitCode`.
2. Imports between source files end in `.js` (`./lib/read.js`), as NodeNext modules require.
3. Prefer Node's built-in modules (`node:fs/promises`, `node:path`, `node:util`) to new dependencies.
4. Check a change by running `npm run typecheck`, then the changed command with `npm run dev -- ...`.
