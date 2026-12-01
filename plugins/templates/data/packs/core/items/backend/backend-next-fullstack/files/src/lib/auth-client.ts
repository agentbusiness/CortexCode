import { magicLinkClient, passkeyClient } from "better-auth/client/plugins";
import { createAuthClient } from "better-auth/react";

/**
 * Sign-in from the pages: `authClient.signUp.email`, `authClient.signIn.email`,
 * `authClient.signIn.magicLink`, `authClient.signIn.passkey`, `authClient.passkey.addPasskey`,
 * `authClient.signOut`, and `authClient.useSession()` in a client component.
 */
export const authClient = createAuthClient({ plugins: [magicLinkClient(), passkeyClient()] });
