Getting the app ready to go online: running the check before publishing and fixing what it finds.

Publishing is the person's action: they press Publish. You run the check and fix what it finds;
you never publish, roll back or take a site off line.

## 1. Run the check

```bash
cx publish check                # secrets, browser settings, dependencies, exposed files, data rules
cx publish check --build        # build first, so the built files are checked too
```

Each line is one finding: `[block]` or `[warn]`, what it is, the file and line, then `fix:` with
the step that fixes it. `[block]` stops the publish; `[warn]` does not.

## 2. Fix each blocking finding

1. Read the file at the line the finding names.
2. Do what its `fix:` says, in the code.
3. A secret written in the code: read it from the environment instead, then tell the person to
   replace that key at its provider (a key that was committed may already be copied).
4. A variable that reaches the browser (`VITE_*`, `NEXT_PUBLIC_*`, `PUBLIC_*`): rename it without
   the prefix and use it only in server code.

## 3. Look at the warnings

1. Fix a warning when its fix is small and sure.
2. A warning that says "could not tell" or "a guess": read the code it names; fix it only when
   the code shows the problem.
3. Say in one line each why you left a warning as it is.

## 4. Check again

```bash
cx publish check
```

Done when no `[block]` line is left. Then tell the person it is ready to publish.

## 5. See what is live

```bash
cx publish list                 # each version: where it answers, who may see it, its state
```
