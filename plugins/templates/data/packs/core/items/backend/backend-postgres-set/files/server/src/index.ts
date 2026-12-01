import { serve } from "@hono/node-server";
import { serveStatic } from "@hono/node-server/serve-static";
import { Hono } from "hono";
import { cors } from "hono/cors";
import { logger } from "hono/logger";
import { auth } from "./auth";
import { env } from "./env";
import { files } from "./routes/files";
import { notes } from "./routes/notes";
import { type AppEnv, withSession } from "./session";
import { storage } from "./storage";
import { diskRoutes } from "./storage/disk";

await storage.prepare();

const app = new Hono<AppEnv>();
app.use(logger());
// The pages' dev server is another address in development: it may call with its cookies.
app.use(
  "*",
  cors({
    origin: env.webOrigins,
    credentials: true,
    allowHeaders: ["Content-Type", "Authorization"],
    allowMethods: ["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"],
  }),
);

// Sign-in: everything under /api/auth (Better Auth).
app.on(["GET", "POST"], "/api/auth/*", (c) => auth.handler(c.req.raw));

app.use("/api/*", withSession);
app.get("/api/health", (c) => c.json({ status: "ok" }));
app.get("/api/me", (c) => c.json({ user: c.get("user") }));
// One line per table's routes; each file holds the table's access rule.
app.route("/api/notes", notes);
app.route("/api/files", files);

const config = env.storage;
if (config.kind === "disk") app.route("/files", diskRoutes(config.dir));

app.onError((error, c) => {
  console.error(error);
  return c.json({ error: env.production ? "Something went wrong." : error.message }, 500);
});

// Live, the same server hands out the built pages (a single-page app gets index.html).
app.use("/*", serveStatic({ root: env.staticDir }));
app.get("*", serveStatic({ path: `${env.staticDir}/index.html` }));

serve({ fetch: app.fetch, port: env.port }, (info) => {
  console.log(`API at http://localhost:${info.port}`);
});
