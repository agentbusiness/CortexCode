Running the project's app to see a change work, reading its errors, and restarting it.

The host runs the app for you: a free port, its own browser tab, restarted when it crashes. You
never start a dev server with `run` and never pick a port.

## 1. See what runs

```bash
cx preview list                 # id  [status]  url  name  tab:<tab_id>, one line per service
```

- `ready`: it answers at the url.
- `starting`: wait for it with `cx preview start --wait`.
- `failed`: the line under it says why. Fix that cause in the code, then restart (step 4).
- `failed` with `Nothing answers at <url>`: the person starts this app themself. Never start it;
  tell them it is not running.
- No service listed: start it (step 2).

## 2. Start it

```bash
cx preview start --wait         # every service the project declares, in order
```

When the answer says nothing tells how to run the app:

1. Ask the person one question: how do they start the app?
2. Keep their answer, so it is never asked again:

```bash
cx preview command web -- npm run dev
```

`web` is the service's name; after `--` comes the command, run at the project root. The app
starts with it at once.

When the person starts the app themself (their answer, or the project's rules keep its servers
theirs), keep only its address. It is shown from there and never started:

```bash
cx preview command web -- http://127.0.0.1:8080/
```

## 3. Read what went wrong

```bash
cx preview events <id>          # build errors, the error screen, exceptions, failed requests
cx preview logs <id>            # the server's own output
```

1. Read the newest error whole.
2. Find its place in the source: the error names a file and line, or search for its text.
3. Fix the cause in the code, not the symptom on the page.
4. Read the events again: an empty answer means the page is clean.

## 4. Restart

The dev server reloads changed source by itself. Restart only after a change to its configuration,
its dependencies or the environment:

```bash
cx preview restart <id>
```

## 5. Look at the page

The preview's tab shows the app. Open it with `look tab:<tab_id>`; the id is in `cx preview list`.
