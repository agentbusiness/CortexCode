# First plan: a command-line tool in Node

The tasks every new Node command-line tool starts with. The person's request decides what goes into each.

1. Interface: the request's options and subcommands in `parseArgs` and the usage text in `src/cli.ts`, replacing the greeting.
2. Work: one file in `src/commands/` per subcommand, with shared logic in `src/lib/`.
3. Input and output: read files or stdin as the request says, print results to stdout and messages to stderr.
4. Package: the command's name in `bin` and a short description in `package.json`.
5. Check: `npm run typecheck` and `npm run build` pass, and each command gives the expected output with `npm run dev -- ...`.
