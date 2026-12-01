import { headers } from "next/headers";
import { auth } from "@/lib/auth";

/** The signed-in person in a route handler, server action or server component; null when nobody is. */
export async function currentUser() {
  const found = await auth.api.getSession({ headers: await headers() });
  return found?.user ?? null;
}

/** The answer a route gives someone who is not signed in. */
export function signInFirst(): Response {
  return Response.json({ error: "Sign in first." }, { status: 401 });
}
