import { betterAuth } from "better-auth";
import { drizzleAdapter } from "better-auth/adapters/drizzle";
import { magicLink } from "better-auth/plugins";
import { passkey } from "better-auth/plugins/passkey";
import { nextCookies } from "better-auth/next-js";
import { db, schema } from "@/db";
import { env } from "@/lib/env";
import { sendMail } from "@/lib/mail";

// Sign-in: email and password, a sign-in link by email, and passkeys, all on from the first run.
// Google and GitHub turn on when their keys are set (GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET,
// GITHUB_CLIENT_ID and GITHUB_CLIENT_SECRET): each needs an app made in its own console first.
const google =
  process.env.GOOGLE_CLIENT_ID && process.env.GOOGLE_CLIENT_SECRET
    ? { google: { clientId: process.env.GOOGLE_CLIENT_ID, clientSecret: process.env.GOOGLE_CLIENT_SECRET } }
    : {};
const github =
  process.env.GITHUB_CLIENT_ID && process.env.GITHUB_CLIENT_SECRET
    ? { github: { clientId: process.env.GITHUB_CLIENT_ID, clientSecret: process.env.GITHUB_CLIENT_SECRET } }
    : {};

// Passkeys belong to the address the pages are served from.
const site = new URL(env.webOrigins[0] ?? env.publicUrl);

export const auth = betterAuth({
  appName: "{{title}}",
  baseURL: env.publicUrl,
  secret: env.authSecret,
  trustedOrigins: env.webOrigins,
  database: drizzleAdapter(db, { provider: "pg", schema }),
  emailAndPassword: { enabled: true, minPasswordLength: 10 },
  socialProviders: { ...google, ...github },
  plugins: [
    magicLink({
      sendMagicLink: async ({ email, url }) => {
        await sendMail(email, "Your sign-in link", `Sign in to {{title}}:\n\n${url}\n\nThe link works once, for five minutes.`);
      },
    }),
    passkey({ rpID: site.hostname, rpName: "{{title}}", origin: site.origin }),
    // Last: lets server actions set the sign-in cookie.
    nextCookies(),
  ],
});

export type User = typeof auth.$Infer.Session.user;
export type Session = typeof auth.$Infer.Session.session;
