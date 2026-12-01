import { createMiddleware } from "hono/factory";
import { auth, type Session, type User } from "./auth";

export type AppEnv = { Variables: { user: User | null; session: Session | null } };

/** Who is asking: the signed-in person, or null. */
export const withSession = createMiddleware<AppEnv>(async (c, next) => {
  const found = await auth.api.getSession({ headers: c.req.raw.headers });
  c.set("user", found?.user ?? null);
  c.set("session", found?.session ?? null);
  await next();
});

/** Routes behind it answer 401 to someone not signed in. */
export const requireUser = createMiddleware<AppEnv>(async (c, next) => {
  if (!c.get("user")) return c.json({ error: "Sign in first." }, 401);
  await next();
});
